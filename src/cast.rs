//! The asciicast v2 model and its writer
//! (<https://docs.asciinema.org/manual/asciicast/v2/>): a JSON header line,
//! then one `[time, code, data]` array per line.

use serde_json::json;

/// What an event is: output the terminal shows, or a marker the player
/// navigates by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Output,
    Marker,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Seconds since the start of the recording.
    pub time: f64,
    pub kind: Kind,
    pub data: String,
}

/// Which scenario a cast shows, so a page can join rendered gherkin to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scenario {
    pub feature: String,
    pub name: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cast {
    pub width: u16,
    pub height: u16,
    pub title: String,
    pub scenario: Scenario,
    pub events: Vec<Event>,
}

impl Cast {
    /// Seconds from start to the last event.
    pub fn duration(&self) -> f64 {
        self.events.last().map_or(0.0, |e| e.time)
    }

    /// The cast as asciicast v2 text: header line, then an event per line.
    pub fn render(&self) -> String {
        let header = json!({
            "version": 2,
            "width": self.width,
            "height": self.height,
            "title": self.title,
            "duration": self.duration(),
            // Not part of asciicast v2: players ignore unknown header keys,
            // and a page reads this to join the cast to its scenario.
            "gherkin": {
                "feature": self.scenario.feature,
                "scenario": self.scenario.name,
                "tags": self.scenario.tags,
            },
        });
        let mut out = format!("{header}\n");
        for event in &self.events {
            let code = match event.kind {
                Kind::Output => "o",
                Kind::Marker => "m",
            };
            out.push_str(&json!([event.time, code, event.data]).to_string());
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn sample() -> Cast {
        Cast {
            width: 100,
            height: 24,
            title: "A second init".into(),
            scenario: Scenario {
                feature: "cli/init.feature".into(),
                name: "A second init".into(),
                tags: vec!["cast".into()],
            },
            events: vec![
                Event { time: 0.0, kind: Kind::Marker, data: "Given a project".into() },
                Event { time: 0.5, kind: Kind::Output, data: "$ ctxloom init\r\n".into() },
            ],
        }
    }

    fn lines(cast: &Cast) -> Vec<Value> {
        cast.render()
            .lines()
            .map(|l| serde_json::from_str(l).expect("each line is JSON"))
            .collect()
    }

    #[test]
    fn test_render_header_is_version_2_with_size_and_title() {
        let header = &lines(&sample())[0];
        assert_eq!(header["version"], 2);
        assert_eq!(header["width"], 100);
        assert_eq!(header["height"], 24);
        assert_eq!(header["title"], "A second init");
    }

    #[test]
    fn test_render_header_carries_the_scenario_identity() {
        let header = &lines(&sample())[0];
        assert_eq!(header["gherkin"]["feature"], "cli/init.feature");
        assert_eq!(header["gherkin"]["scenario"], "A second init");
        assert_eq!(header["gherkin"]["tags"][0], "cast");
    }

    #[test]
    fn test_render_header_states_the_duration() {
        assert_eq!(lines(&sample())[0]["duration"], 0.5);
    }

    #[test]
    fn test_render_events_are_time_code_data_arrays() {
        let all = lines(&sample());
        assert_eq!(all[1], serde_json::json!([0.0, "m", "Given a project"]));
        assert_eq!(all[2], serde_json::json!([0.5, "o", "$ ctxloom init\r\n"]));
    }

    #[test]
    fn test_render_ends_with_a_newline_and_one_line_per_event() {
        let text = sample().render();
        assert!(text.ends_with('\n'));
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn test_render_keeps_control_bytes_in_event_data_round_tripping() {
        let mut cast = sample();
        cast.events[1].data = "a\nb\u{1b}[1mc\"".into();
        let all = lines(&cast);
        assert_eq!(all[2][2], "a\nb\u{1b}[1mc\"");
        assert_eq!(cast.render().lines().count(), 3);
    }

    #[test]
    fn test_duration_of_an_empty_cast_is_zero() {
        let mut cast = sample();
        cast.events.clear();
        assert_eq!(cast.duration(), 0.0);
    }

    #[test]
    fn test_duration_is_the_last_event_time() {
        assert_eq!(sample().duration(), 0.5);
    }
}
