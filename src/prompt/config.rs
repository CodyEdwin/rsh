//! Prompt configuration and the `prompt` builtin's settings language.

use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Rainbow,
    Powerline,
    Minimal,
    Plain,
}

impl Theme {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "rainbow" => Theme::Rainbow,
            "powerline" => Theme::Powerline,
            "minimal" => Theme::Minimal,
            "plain" => Theme::Plain,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Theme::Rainbow => "rainbow",
            Theme::Powerline => "powerline",
            Theme::Minimal => "minimal",
            Theme::Plain => "plain",
        }
    }

    pub const ALL: [Theme; 4] = [
        Theme::Rainbow,
        Theme::Powerline,
        Theme::Minimal,
        Theme::Plain,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyphs {
    Nerd,
    Unicode,
    Ascii,
}

impl Glyphs {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "nerd" => Glyphs::Nerd,
            "unicode" => Glyphs::Unicode,
            "ascii" => Glyphs::Ascii,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Glyphs::Nerd => "nerd",
            Glyphs::Unicode => "unicode",
            Glyphs::Ascii => "ascii",
        }
    }

    pub const ALL: [Glyphs; 3] = [Glyphs::Nerd, Glyphs::Unicode, Glyphs::Ascii];
}

/// Names accepted in `prompt segments ...` and `prompt rsegments ...`.
pub const SEGMENT_NAMES: &[&str] = &[
    "status", "duration", "user", "host", "path", "git", "time", "battery", "jobs", "ssh", "cmd",
    "exit", "venv",
];

#[derive(Clone, Debug, PartialEq)]
pub struct PromptConfig {
    /// Left prompt segments, in order.
    pub segments: Vec<String>,
    /// Right prompt segments, in order.
    pub rsegments: Vec<String>,
    pub symbol: String,
    pub show_time: bool,
    pub show_battery: bool,
    pub show_duration: bool,
    pub theme: Theme,
    pub glyphs: Glyphs,
    /// Collapse previous prompts to a single symbol once a command is accepted.
    pub transient: bool,
    /// Accepted for p10k-style configuration compatibility and shown by
    /// `prompt show`. Prompts are always painted immediately and slow facts
    /// fill in asynchronously, so this flag is currently informational.
    pub instant: bool,
    /// Minimum duration (seconds) before the automatic duration segment shows.
    pub duration_min: f64,
}

impl Default for PromptConfig {
    fn default() -> Self {
        Self {
            segments: vec!["status".into(), "user".into(), "path".into(), "git".into()],
            rsegments: vec!["time".into(), "battery".into()],
            symbol: "»".into(),
            show_time: true,
            show_battery: true,
            show_duration: true,
            theme: Theme::Rainbow,
            glyphs: Glyphs::Unicode,
            transient: false,
            instant: true,
            duration_min: 0.4,
        }
    }
}

fn print_bool(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

fn parse_toggle(s: &str) -> Option<bool> {
    Some(match s.to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => true,
        "0" | "off" | "false" | "no" => false,
        _ => return None,
    })
}

impl PromptConfig {
    /// Apply one `prompt ...` command. Returns an optional message that the
    /// builtin should print (when querying a setting).
    pub fn apply_command(&mut self, args: &[String]) -> Result<Option<String>, String> {
        let Some(what) = args.first().map(String::as_str) else {
            return Ok(Some(self.pretty_json()));
        };
        match what {
            "show" => Ok(Some(self.pretty_json())),
            "segments" | "rsegments" => {
                if args.len() == 1 {
                    let current = if what == "segments" {
                        &self.segments
                    } else {
                        &self.rsegments
                    };
                    return Ok(Some(current.join(" ")));
                }
                let mut list = Vec::new();
                for name in &args[1..] {
                    let n = name.to_ascii_lowercase();
                    // "user@host" is accepted as a convenience for the two segments.
                    if n == "user@host" || n == "userhost" {
                        list.push("user".to_string());
                        list.push("host".to_string());
                        continue;
                    }
                    if !SEGMENT_NAMES.contains(&n.as_str()) {
                        return Err(format!(
                            "prompt: unknown segment '{name}' (known: {})",
                            SEGMENT_NAMES.join(" ")
                        ));
                    }
                    list.push(n);
                }
                if what == "segments" {
                    self.segments = list;
                } else {
                    self.rsegments = list;
                }
                Ok(None)
            }
            "theme" => {
                let Some(name) = args.get(1) else {
                    return Ok(Some(self.theme.as_str().to_string()));
                };
                self.theme = Theme::parse(&name.to_ascii_lowercase()).ok_or_else(|| {
                    format!("prompt: unknown theme '{name}' (rainbow, powerline, minimal, plain)")
                })?;
                Ok(None)
            }
            "glyphs" => {
                let Some(name) = args.get(1) else {
                    return Ok(Some(self.glyphs.as_str().to_string()));
                };
                self.glyphs = Glyphs::parse(&name.to_ascii_lowercase()).ok_or_else(|| {
                    format!("prompt: unknown glyph set '{name}' (nerd, unicode, ascii)")
                })?;
                Ok(None)
            }
            "symbol" => {
                if args.len() == 1 {
                    return Ok(Some(self.symbol.clone()));
                }
                self.symbol = args[1..].join(" ");
                Ok(None)
            }
            "time" | "battery" | "duration" | "transient" | "instant" => {
                let current = match what {
                    "time" => self.show_time,
                    "battery" => self.show_battery,
                    "duration" => self.show_duration,
                    "transient" => self.transient,
                    _ => self.instant,
                };
                if args.len() == 1 {
                    return Ok(Some(format!("{what}: {}", print_bool(current))));
                }
                let value = parse_toggle(&args[1])
                    .ok_or_else(|| format!("prompt: expected on/off after '{what}'"))?;
                match what {
                    "time" => self.show_time = value,
                    "battery" => self.show_battery = value,
                    "duration" => self.show_duration = value,
                    "transient" => self.transient = value,
                    _ => self.instant = value,
                }
                Ok(None)
            }
            "duration-min" => {
                let Some(v) = args.get(1) else {
                    return Ok(Some(format!("{:.1}", self.duration_min)));
                };
                let secs: f64 = v
                    .parse()
                    .map_err(|_| format!("prompt: invalid duration-min '{v}'"))?;
                if !secs.is_finite() || secs < 0.0 {
                    return Err("prompt: duration-min must be a non-negative number".into());
                }
                self.duration_min = secs;
                Ok(None)
            }
            other => Err(format!(
                "prompt: unknown setting '{other}' (try show, segments, rsegments, theme, glyphs, symbol, time, battery, duration, transient, instant)"
            )),
        }
    }

    pub fn pretty_json(&self) -> String {
        let segments: Vec<&str> = self.segments.iter().map(String::as_str).collect();
        let rsegments: Vec<&str> = self.rsegments.iter().map(String::as_str).collect();
        let value = json!({
            "segments": segments,
            "rsegments": rsegments,
            "symbol": self.symbol,
            "show_time": self.show_time,
            "show_battery": self.show_battery,
            "show_duration": self.show_duration,
            "theme": self.theme.as_str(),
            "glyphs": self.glyphs.as_str(),
            "transient": self.transient,
            "instant": self.instant,
        });
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn v0_prompt_settings_still_work() {
        let mut cfg = PromptConfig::default();
        assert!(
            cfg.apply_command(&args(&["segments", "status", "user", "path", "git"]))
                .unwrap()
                .is_none()
        );
        assert_eq!(cfg.segments, args(&["status", "user", "path", "git"]));
        cfg.apply_command(&args(&["symbol", "λ"])).unwrap();
        assert_eq!(cfg.symbol, "λ");
        cfg.apply_command(&args(&["battery", "off"])).unwrap();
        assert!(!cfg.show_battery);
        assert_eq!(
            cfg.apply_command(&args(&["battery"])).unwrap().unwrap(),
            "battery: off"
        );
        cfg.apply_command(&args(&["duration", "1"])).unwrap();
        assert!(cfg.show_duration);
        assert_eq!(
            cfg.apply_command(&args(&["segments"])).unwrap().unwrap(),
            "status user path git"
        );
        assert!(
            cfg.apply_command(&args(&["segments", "status", "user@host"]))
                .unwrap()
                .is_none()
        );
        assert_eq!(cfg.segments, args(&["status", "user", "host"]));
        let shown = cfg.apply_command(&args(&["show"])).unwrap().unwrap();
        assert!(shown.contains("\"theme\""));
    }

    #[test]
    fn themes_glyphs_and_errors() {
        let mut cfg = PromptConfig::default();
        cfg.apply_command(&args(&["theme", "powerline"])).unwrap();
        assert_eq!(cfg.theme, Theme::Powerline);
        cfg.apply_command(&args(&["glyphs", "nerd"])).unwrap();
        assert_eq!(cfg.glyphs, Glyphs::Nerd);
        assert!(cfg.apply_command(&args(&["theme", "nope"])).is_err());
        assert!(cfg.apply_command(&args(&["segments", "bogus"])).is_err());
        assert!(cfg.apply_command(&args(&["time", "maybe"])).is_err());
        assert!(cfg.apply_command(&args(&["unknown"])).is_err());
        assert!(cfg.apply_command(&args(&["duration-min", "-1"])).is_err());
        cfg.apply_command(&args(&["transient", "on"])).unwrap();
        assert!(cfg.transient);
        assert_eq!(
            cfg.apply_command(&args(&["theme"])).unwrap().unwrap(),
            "powerline"
        );
        assert_eq!(
            cfg.apply_command(&args(&["glyphs"])).unwrap().unwrap(),
            "nerd"
        );
    }
}
