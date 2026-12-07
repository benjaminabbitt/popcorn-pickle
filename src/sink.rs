//! Where a cast lands: the path comes from the scenario's identity (its
//! feature and name), never from the harness's own configuration, so the
//! same scenario names the same file under any runner.

use crate::cast::{Cast, Scenario};
use std::path::{Component, Path, PathBuf};

impl Scenario {
    /// `<feature path without its extension>/<scenario name as a slug>.cast`.
    pub fn cast_path(&self) -> PathBuf {
        // Only named components: a feature path never climbs out of `dir`.
        let mut path: PathBuf = Path::new(&self.feature)
            .with_extension("")
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
            .collect();
        path.push(format!("{}.cast", slug(&self.name)));
        path
    }
}

/// Lower-case alphanumerics, other runs as one `-`, none at the ends.
pub(crate) fn slug(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        "scenario".to_string()
    } else {
        words.join("-")
    }
}

impl Cast {
    /// Write the cast at its scenario's path under `dir`, making the
    /// directories; the path written.
    ///
    /// A cast comes only from [`crate::capture::Recorder::finish`], which
    /// checked it for declared secrets and token shapes, and cannot be
    /// changed after. As a second check, a cast holding a token-shaped
    /// string ([`crate::secret::TOKEN_PATTERNS`]) is refused here with
    /// [`std::io::ErrorKind::InvalidData`] and nothing is written.
    pub fn write_under(&self, dir: &Path) -> std::io::Result<PathBuf> {
        crate::secret::verify(self, &crate::secret::Secrets::default()).map_err(|(place, leak)| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("no cast written: {leak} found in {place}"))
        })?;
        let path = dir.join(self.scenario.cast_path());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, self.render())?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Event, Kind};

    fn scenario(feature: &str, name: &str) -> Scenario {
        Scenario { feature: feature.into(), name: name.into(), ..Default::default() }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("popcorn-pickle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_cast_path_is_the_feature_without_extension_then_the_name_slug() {
        assert_eq!(
            scenario("cli/init.feature", "A first init").cast_path(),
            PathBuf::from("cli/init/a-first-init.cast")
        );
    }

    #[test]
    fn test_cast_path_slug_collapses_punctuation_and_trims_dashes() {
        assert_eq!(
            scenario("a.feature", "  Search: finds \"x\" -- by name!  ").cast_path(),
            PathBuf::from("a/search-finds-x-by-name.cast")
        );
    }

    #[test]
    fn test_cast_path_of_a_nameless_scenario_is_still_a_file() {
        assert_eq!(scenario("a.feature", "!!!").cast_path(), PathBuf::from("a/scenario.cast"));
    }

    #[test]
    fn test_write_under_makes_directories_and_writes_the_rendered_cast() {
        let dir = scratch("write");
        let cast = Cast {
            width: 80,
            height: 24,
            title: "t".into(),
            scenario: scenario("cli/init.feature", "A first init"),
            events: vec![Event { time: 0.0, kind: Kind::Output, data: "$ ".into() }],
            outcome: crate::capture::Outcome::Passed,
            failed_step: None,
        };
        let path = cast.write_under(&dir).unwrap();
        assert_eq!(path, dir.join("cli/init/a-first-init.cast"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), cast.render());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_write_under_refuses_a_cast_holding_a_token_and_writes_nothing() {
        let dir = scratch("token");
        let token = "sk-ant-oat01-FAKEfakeFAKEfake0123456789-not-real"; // gitleaks:allow
        let cast = Cast {
            width: 80,
            height: 24,
            title: "t".into(),
            scenario: scenario("cli/init.feature", "A first init"),
            events: vec![Event { time: 0.0, kind: Kind::Output, data: format!("KEY={token}") }],
            outcome: crate::capture::Outcome::Passed,
            failed_step: None,
        };
        let err = cast.write_under(&dir).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        for text in [err.to_string(), format!("{err:?}")] {
            assert!(!text.contains("sk-ant-"), "{text}");
            assert!(!text.contains("FAKE"), "{text}");
        }
        assert!(!dir.exists());
    }
}
