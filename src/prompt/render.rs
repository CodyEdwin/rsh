//! Powerlevel10k-style prompt rendering: segments, themes, glyph fallbacks and
//! ANSI colouring. Rendering is pure: all inputs come from `PromptFacts`, which
//! makes the output deterministic and unit-testable.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use unicode_width::UnicodeWidthStr;

use crate::prompt::config::{Glyphs, PromptConfig, Theme};
use crate::prompt::info::{BatteryInfo, GitInfo};

/// Everything needed to paint one prompt. Slow values (git, battery) are
/// supplied by the async prompt worker; the rest is cheap local state.
pub struct PromptFacts<'a> {
    pub config: &'a PromptConfig,
    pub cwd: &'a Path,
    pub home: Option<&'a str>,
    pub user: &'a str,
    pub host: &'a str,
    pub git: Option<&'a GitInfo>,
    pub battery: Option<&'a BatteryInfo>,
    pub last_status: i32,
    pub last_duration: f64,
    pub jobs: usize,
    pub now: Option<SystemTime>,
    pub color: bool,
    pub ssh: bool,
    pub venv: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderedPrompt {
    pub left: String,
    pub right: String,
}

/// Should prompt ANSI colours be emitted? Respects NO_COLOR and TERM=dumb.
pub fn colors_enabled() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    !matches!(std::env::var("TERM").as_deref(), Ok("dumb"))
}

/// Remove ANSI SGR sequences from a string (used by tests and helpers).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn visible_width(s: &str) -> usize {
    UnicodeWidthStr::width(strip_ansi(s).as_str())
}

// ---------------------------------------------------------------------------
// Segment content
// ---------------------------------------------------------------------------

fn icon<'a>(glyphs: Glyphs, nerd: &'a str, unicode: &'a str, ascii: &'a str) -> &'a str {
    match glyphs {
        Glyphs::Nerd => nerd,
        Glyphs::Unicode => unicode,
        Glyphs::Ascii => ascii,
    }
}

fn format_duration(secs: f64) -> String {
    if secs < 60.0 {
        format!("{secs:.2}s")
    } else if secs < 3600.0 {
        let m = (secs / 60.0).floor() as u64;
        let s = (secs % 60.0).floor() as u64;
        format!("{m}m{s:02}s")
    } else {
        let h = (secs / 3600.0).floor() as u64;
        let m = ((secs % 3600.0) / 60.0).floor() as u64;
        format!("{h}h{m:02}m")
    }
}

fn local_hhmm(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    // SAFETY: localtime_r writes into the provided tm and is thread-safe.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return "--:--".into();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

/// Shorten a path for display: `$HOME` becomes `~`, and very deep paths keep
/// their last three components behind an ellipsis.
pub fn shorten_path(cwd: &Path, home: Option<&str>) -> String {
    let raw = cwd.to_string_lossy();
    let display = match home {
        Some(home) if !home.is_empty() => {
            if raw == home {
                "~".to_string()
            } else if let Some(rest) = raw.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
                format!("~/{rest}")
            } else {
                raw.into_owned()
            }
        }
        _ => raw.into_owned(),
    };
    let parts: Vec<&str> = display.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 4 {
        return display;
    }
    let tail = &parts[parts.len() - 3..];
    format!("…/{}", tail.join("/"))
}

fn short_host(host: &str) -> &str {
    host.split('.').next().unwrap_or(host)
}

/// Plain text (with icons, no ANSI) for a segment, or None when hidden.
fn segment_content(name: &str, facts: &PromptFacts<'_>) -> Option<String> {
    let cfg = facts.config;
    let glyphs = cfg.glyphs;
    let host_in_segments = cfg
        .segments
        .iter()
        .chain(cfg.rsegments.iter())
        .any(|s| s == "host");
    match name {
        "status" => {
            if facts.last_status == 0 {
                None
            } else {
                Some(format!(
                    "{} {}",
                    icon(glyphs, "\u{f00d}", "✘", "x"),
                    facts.last_status
                ))
            }
        }
        "exit" => {
            let mark = if facts.last_status == 0 {
                icon(glyphs, "\u{f00c}", "✔", "ok")
            } else {
                icon(glyphs, "\u{f00d}", "✘", "x")
            };
            Some(format!("{mark} {}", facts.last_status))
        }
        "duration" => {
            if !cfg.show_duration || facts.last_duration < cfg.duration_min {
                return None;
            }
            let prefix = icon(glyphs, "\u{f252} ", "", "");
            Some(format!("{prefix}{}", format_duration(facts.last_duration)))
        }
        "user" => {
            let user = if facts.user.is_empty() {
                "user"
            } else {
                facts.user
            };
            if host_in_segments {
                Some(user.to_string())
            } else {
                Some(format!("{user}@{}", short_host(facts.host)))
            }
        }
        "host" => {
            let prefix = icon(glyphs, "\u{f233} ", "", "");
            Some(format!("{prefix}{}", short_host(facts.host)))
        }
        "path" => {
            let prefix = icon(glyphs, "\u{f07b} ", "", "");
            Some(format!("{prefix}{}", shorten_path(facts.cwd, facts.home)))
        }
        "git" => {
            let git = facts.git?;
            let branch_icon = match glyphs {
                Glyphs::Nerd => "\u{e0a0} ",
                Glyphs::Unicode => "⎇ ",
                Glyphs::Ascii => "git:",
            };
            let mut text = format!("{branch_icon}{}", git.label());
            if git.ahead > 0 {
                let s = match glyphs {
                    Glyphs::Ascii => format!("+{}", git.ahead),
                    _ => format!("↑{}", git.ahead),
                };
                text.push(' ');
                text.push_str(&s);
            }
            if git.behind > 0 {
                let s = match glyphs {
                    Glyphs::Ascii => format!("-{}", git.behind),
                    _ => format!("↓{}", git.behind),
                };
                text.push(' ');
                text.push_str(&s);
            }
            if git.staged > 0 {
                text.push_str(&format!(" +{}", git.staged));
            }
            if git.unstaged > 0 {
                text.push_str(&format!(" !{}", git.unstaged));
            }
            if git.untracked > 0 {
                text.push_str(&format!(" ?{}", git.untracked));
            }
            if git.conflicts > 0 {
                let marker = icon(glyphs, "✖", "✖", "x");
                text.push_str(&format!(" {marker}{}", git.conflicts));
            }
            if git.stash > 0 {
                let marker = icon(glyphs, "≡", "≡", "$");
                text.push_str(&format!(" {marker}{}", git.stash));
            }
            Some(text)
        }
        "time" => {
            if !cfg.show_time {
                return None;
            }
            let prefix = icon(glyphs, "\u{f017} ", "", "");
            let now = facts.now.unwrap_or_else(SystemTime::now);
            Some(format!("{prefix}{}", local_hhmm(now)))
        }
        "battery" => {
            if !cfg.show_battery {
                return None;
            }
            let b = facts.battery?;
            let icon_text = match glyphs {
                Glyphs::Nerd => {
                    if b.charging {
                        "\u{f0e7}"
                    } else if b.capacity > 75 {
                        "\u{f240}"
                    } else if b.capacity > 40 {
                        "\u{f241}"
                    } else if b.capacity > 15 {
                        "\u{f242}"
                    } else {
                        "\u{f244}"
                    }
                }
                Glyphs::Unicode => {
                    if b.charging {
                        "⚡"
                    } else {
                        "▰"
                    }
                }
                Glyphs::Ascii => "bat",
            };
            Some(format!("{icon_text} {}%", b.capacity))
        }
        "jobs" => {
            if facts.jobs == 0 {
                return None;
            }
            let prefix = icon(glyphs, "\u{f013} ", "⚙ ", "jobs ");
            Some(format!("{prefix}{}", facts.jobs))
        }
        "ssh" => {
            if !facts.ssh {
                return None;
            }
            let prefix = icon(glyphs, "\u{f0c2} ", "", "");
            Some(format!("{prefix}ssh"))
        }
        "venv" => {
            let venv = facts.venv?;
            let prefix = icon(glyphs, "\u{f1b3} ", "", "");
            Some(format!("{prefix}({venv})"))
        }
        _ => None,
    }
}

/// Replace control characters (from hostile directory names, environment
/// values, etc.) so prompt text cannot inject terminal escape sequences.
/// ANSI styling is added later by `paint`.
fn sanitize_prompt_text(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Ordered (segment-name, text) pairs for a side.
fn collect_segments(
    names: &[String],
    facts: &PromptFacts<'_>,
    auto_duration: bool,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names {
        if let Some(text) = segment_content(name, facts) {
            out.push((name.clone(), sanitize_prompt_text(&text)));
        }
    }
    if auto_duration
        && facts.config.show_duration
        && facts.last_duration >= facts.config.duration_min
        && !names.iter().any(|n| n == "duration")
    {
        if let Some(text) = segment_content("duration", facts) {
            out.push(("duration".to_string(), sanitize_prompt_text(&text)));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Colours and themes
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct Style {
    fg: Option<u16>,
    bg: Option<u16>,
    bold: bool,
}

fn paint(text: &str, style: Style, color: bool) -> String {
    if !color || (style.fg.is_none() && style.bg.is_none() && !style.bold) {
        return text.to_string();
    }
    let mut codes = String::new();
    if style.bold {
        codes.push_str("1;");
    }
    if let Some(fg) = style.fg {
        codes.push_str(&format!("38;5;{fg};"));
    }
    if let Some(bg) = style.bg {
        codes.push_str(&format!("48;5;{bg};"));
    }
    let codes = codes.trim_end_matches(';');
    format!("\x1b[{codes}m{text}\x1b[0m")
}

fn is_git_dirty(name: &str, facts: &PromptFacts<'_>) -> bool {
    name == "git" && facts.git.is_some_and(GitInfo::is_dirty)
}

/// Foreground accent for rainbow/minimal themes (256-colour indexes).
fn accent(name: &str, facts: &PromptFacts<'_>) -> u16 {
    match name {
        "status" => 203,
        "exit" => {
            if facts.last_status == 0 {
                70
            } else {
                203
            }
        }
        "user" => 39,
        "host" => 245,
        "path" => 39,
        "git" => {
            if is_git_dirty(name, facts) {
                214
            } else {
                70
            }
        }
        "duration" => 141,
        "jobs" => 178,
        "time" => 245,
        "battery" => {
            if facts
                .battery
                .is_some_and(|b| b.capacity <= 15 && !b.charging)
            {
                203
            } else {
                76
            }
        }
        "ssh" => 203,
        "venv" => 72,
        _ => 245,
    }
}

/// Background block colour for the powerline theme.
fn block_bg(name: &str, facts: &PromptFacts<'_>) -> u16 {
    match name {
        "status" => 160,
        "exit" => {
            if facts.last_status == 0 {
                35
            } else {
                160
            }
        }
        "user" => 24,
        "host" => 238,
        "path" => 31,
        "git" => {
            if is_git_dirty(name, facts) {
                130
            } else {
                28
            }
        }
        "duration" => 60,
        "jobs" => 130,
        "time" => 238,
        "battery" => {
            if facts
                .battery
                .is_some_and(|b| b.capacity <= 15 && !b.charging)
            {
                160
            } else {
                28
            }
        }
        "ssh" => 160,
        "venv" => 30,
        _ => 238,
    }
}

fn arrow_right(glyphs: Glyphs) -> &'static str {
    match glyphs {
        Glyphs::Nerd => "\u{e0b0}",
        Glyphs::Unicode => "▶",
        Glyphs::Ascii => ">",
    }
}

fn render_plain(items: &[(String, String)]) -> String {
    items
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn render_rainbow(items: &[(String, String)], facts: &PromptFacts<'_>) -> String {
    let mut out = String::new();
    for (i, (name, text)) in items.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let bold = matches!(name.as_str(), "user" | "path" | "git");
        out.push_str(&paint(
            text,
            Style {
                fg: Some(accent(name, facts)),
                bg: None,
                bold,
            },
            true,
        ));
    }
    out
}

fn render_minimal(items: &[(String, String)], facts: &PromptFacts<'_>) -> String {
    let mut out = String::new();
    for (i, (name, text)) in items.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&paint(
            text,
            Style {
                fg: Some(accent(name, facts)),
                bg: None,
                bold: false,
            },
            true,
        ));
    }
    out
}

fn render_powerline(items: &[(String, String)], facts: &PromptFacts<'_>) -> String {
    let arrow = arrow_right(facts.config.glyphs);
    let mut out = String::new();
    let mut prev_bg: Option<u16> = None;
    for (name, text) in items {
        let bg = block_bg(name, facts);
        if let Some(pb) = prev_bg {
            out.push_str(&paint(
                arrow,
                Style {
                    fg: Some(pb),
                    bg: Some(bg),
                    bold: false,
                },
                true,
            ));
        }
        out.push_str(&paint(
            &format!(" {text} "),
            Style {
                fg: Some(231),
                bg: Some(bg),
                bold: false,
            },
            true,
        ));
        prev_bg = Some(bg);
    }
    if let Some(pb) = prev_bg {
        out.push_str(&paint(
            arrow,
            Style {
                fg: Some(pb),
                bg: None,
                bold: false,
            },
            true,
        ));
    }
    out
}

fn render_side(items: &[(String, String)], facts: &PromptFacts<'_>) -> String {
    if items.is_empty() {
        return String::new();
    }
    if !facts.color || facts.config.theme == Theme::Plain {
        return render_plain(items);
    }
    match facts.config.theme {
        Theme::Rainbow => render_rainbow(items, facts),
        Theme::Minimal => render_minimal(items, facts),
        Theme::Powerline => render_powerline(items, facts),
        Theme::Plain => render_plain(items),
    }
}

/// Render the left and right prompts.
pub fn render_prompt(facts: &PromptFacts<'_>) -> RenderedPrompt {
    let left_items = collect_segments(&facts.config.segments, facts, true);
    let right_items = collect_segments(&facts.config.rsegments, facts, false);
    let mut left = render_side(&left_items, facts);
    let right = render_side(&right_items, facts);
    if !left.is_empty() {
        left.push(' ');
    }
    RenderedPrompt { left, right }
}

/// Render the prompt indicator (the symbol right before the cursor).
pub fn render_indicator(config: &PromptConfig, last_status: i32, color: bool) -> String {
    let symbol = config.symbol.as_str();
    if !color || config.theme == Theme::Plain {
        return format!("{symbol} ");
    }
    let fg = if last_status == 0 { 70 } else { 203 };
    format!(
        "{} ",
        paint(
            symbol,
            Style {
                fg: Some(fg),
                bg: None,
                bold: true,
            },
            true,
        )
    )
}

/// Indicator shown on continuation lines of a multi-line command.
pub fn render_multiline_indicator(config: &PromptConfig, color: bool) -> String {
    let glyph = match config.glyphs {
        Glyphs::Nerd | Glyphs::Unicode => "…",
        Glyphs::Ascii => ">",
    };
    if !color || config.theme == Theme::Plain {
        format!("{glyph} ")
    } else {
        format!(
            "{} ",
            paint(
                glyph,
                Style {
                    fg: Some(245),
                    ..Style::default()
                },
                true
            )
        )
    }
}

/// Indicator shown during `Ctrl-R` history search.
pub fn render_history_indicator(
    config: &PromptConfig,
    term: &str,
    failing: bool,
    color: bool,
) -> String {
    let prefix = if failing { "failing " } else { "" };
    let text = format!("({prefix}reverse-search: {term}) ");
    if !color || config.theme == Theme::Plain {
        text
    } else {
        paint(
            &text,
            Style {
                fg: Some(if failing { 203 } else { 114 }),
                ..Style::default()
            },
            true,
        )
    }
}

/// A minimal transient prompt used by reedline after a command is accepted:
/// only the symbol is repainted, collapsing previous multi-line prompts.
pub fn render_transient(config: &PromptConfig, last_status: i32, color: bool) -> String {
    render_indicator(config, last_status, color)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::prompt::config::Theme;
    use std::path::PathBuf;
    use std::time::Duration;

    fn sample_git() -> GitInfo {
        GitInfo {
            branch: "main".into(),
            detached: false,
            oid: Some("0123456789abcdef".into()),
            ahead: 2,
            behind: 1,
            staged: 1,
            unstaged: 2,
            untracked: 3,
            conflicts: 0,
            stash: 1,
            upstream: Some("origin/main".into()),
        }
    }

    fn battery() -> BatteryInfo {
        BatteryInfo {
            capacity: 82,
            status: "Discharging".into(),
            charging: false,
        }
    }

    fn facts<'a>(
        cfg: &'a PromptConfig,
        cwd: &'a Path,
        git: Option<&'a GitInfo>,
        battery: Option<&'a BatteryInfo>,
    ) -> PromptFacts<'a> {
        PromptFacts {
            config: cfg,
            cwd,
            home: Some("/home/reich"),
            user: "reich",
            host: "archbox.local",
            git,
            battery,
            last_status: 0,
            last_duration: 0.0,
            jobs: 0,
            now: None,
            color: false,
            ssh: false,
            venv: None,
        }
    }

    #[test]
    fn plain_prompt_contains_all_requested_segments() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["status".into(), "user".into(), "path".into(), "git".into()];
        cfg.rsegments = vec!["time".into(), "battery".into()];
        let cwd = PathBuf::from("/home/reich/Projects/rsh");
        let git = sample_git();
        let bat = battery();
        let mut f = facts(&cfg, &cwd, Some(&git), Some(&bat));
        f.last_status = 7;
        f.last_duration = 1.25;
        let rendered = render_prompt(&f);
        assert_eq!(
            rendered.left.trim_end(),
            "x 7 reich@archbox ~/Projects/rsh git:main +2 -1 +1 !2 ?3 $1 1.25s"
        );
        let right = rendered.right;
        assert!(right.contains("bat 82%"), "{right}");
        assert!(right.matches(':').count() == 1, "{right}");
        assert!(!rendered.left.contains('\x1b'));
        assert_eq!(strip_ansi(&rendered.left), rendered.left);
    }

    #[test]
    fn clean_status_and_git_hidden_when_absent() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["status".into(), "user".into(), "path".into(), "git".into()];
        cfg.rsegments = vec![];
        let cwd = PathBuf::from("/tmp");
        let f = facts(&cfg, &cwd, None, None);
        let rendered = render_prompt(&f);
        assert_eq!(rendered.left.trim_end(), "reich@archbox /tmp");
        assert_eq!(rendered.right, "");
        assert!(!rendered.left.contains("git"));
    }

    #[test]
    fn segments_are_configurable_and_order_is_respected() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["path".into(), "user".into(), "host".into()];
        cfg.rsegments = vec!["jobs".into(), "venv".into()];
        let cwd = PathBuf::from("/home/reich");
        let git = sample_git();
        let mut f = facts(&cfg, &cwd, Some(&git), None);
        f.jobs = 2;
        f.venv = Some("dev");
        let rendered = render_prompt(&f);
        assert_eq!(rendered.left.trim_end(), "~ reich archbox");
        assert_eq!(rendered.right, "jobs 2 (dev)");
    }

    #[test]
    fn toggles_hide_time_battery_and_duration() {
        let mut cfg = PromptConfig::default();
        cfg.show_time = false;
        cfg.show_battery = false;
        cfg.show_duration = false;
        cfg.segments = vec!["path".into()];
        cfg.rsegments = vec!["time".into(), "battery".into()];
        let cwd = PathBuf::from("/tmp");
        let bat = battery();
        let mut f = facts(&cfg, &cwd, None, Some(&bat));
        f.last_duration = 12.0;
        let rendered = render_prompt(&f);
        assert_eq!(rendered.right, "");
        assert!(!rendered.left.contains("12.0s"));
    }

    #[test]
    fn duration_auto_appends_only_after_threshold() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["path".into()];
        cfg.rsegments = vec![];
        let cwd = PathBuf::from("/tmp");
        let mut f = facts(&cfg, &cwd, None, None);
        f.last_duration = 0.2;
        assert_eq!(render_prompt(&f).left.trim_end(), "/tmp");
        f.last_duration = 1.25;
        assert_eq!(render_prompt(&f).left.trim_end(), "/tmp 1.25s");
        f.last_duration = 95.0;
        assert_eq!(render_prompt(&f).left.trim_end(), "/tmp 1m35s");
    }

    #[test]
    fn colors_follow_theme_and_can_be_disabled() {
        let cwd = PathBuf::from("/home/reich/Projects/rsh");
        let git = sample_git();
        let bat = battery();

        let mut cfg = PromptConfig::default();
        cfg.theme = Theme::Rainbow;
        cfg.segments = vec!["status".into(), "user".into(), "path".into(), "git".into()];
        cfg.rsegments = vec!["battery".into()];
        let mut f = facts(&cfg, &cwd, Some(&git), Some(&bat));
        f.last_status = 2;
        f.color = true;
        let rendered = render_prompt(&f);
        assert!(rendered.left.contains("\x1b["));
        assert!(rendered.left.contains("38;5;203m"), "{:?}", rendered.left);
        assert_eq!(
            strip_ansi(&rendered.left).trim_end(),
            "✘ 2 reich@archbox ~/Projects/rsh ⎇ main ↑2 ↓1 +1 !2 ?3 ≡1"
        );
        // Rendering with color disabled has no escapes at all.
        f.color = false;
        assert!(!render_prompt(&f).left.contains('\x1b'));
    }

    #[test]
    fn powerline_theme_uses_background_blocks_and_arrows() {
        let cwd = PathBuf::from("/home/reich/Projects/rsh");
        let git = sample_git();
        let mut cfg = PromptConfig::default();
        cfg.theme = Theme::Powerline;
        cfg.glyphs = Glyphs::Nerd;
        cfg.segments = vec!["user".into(), "path".into(), "git".into()];
        cfg.rsegments = vec![];
        let rendered = {
            let mut f = facts(&cfg, &cwd, Some(&git), None);
            f.color = true;
            render_prompt(&f)
        };
        assert!(rendered.left.contains("48;5;24m"), "{:?}", rendered.left);
        assert!(rendered.left.contains("48;5;31m"), "{:?}", rendered.left);
        assert!(rendered.left.contains("48;5;130m"), "{:?}", rendered.left);
        assert!(rendered.left.contains("\u{e0b0}"), "{:?}", rendered.left);
        let plain = strip_ansi(&rendered.left);
        assert!(plain.contains(" reich@archbox "), "{plain:?}");
        assert!(plain.contains(" ~/Projects/rsh "), "{plain:?}");
        assert!(plain.contains(" main "), "{plain:?}");
        // ASCII fallback has no nerd glyphs.
        cfg.glyphs = Glyphs::Ascii;
        let f = PromptFacts {
            color: true,
            ..facts(&cfg, &cwd, Some(&git), None)
        };
        let ascii = render_prompt(&f).left;
        assert!(!ascii.contains('\u{e0b0}'));
        assert!(strip_ansi(&ascii).contains('>'));
    }

    #[test]
    fn minimal_and_plain_themes() {
        let cwd = PathBuf::from("/tmp");
        let cfg_plain = PromptConfig {
            theme: Theme::Plain,
            glyphs: Glyphs::Ascii,
            segments: vec!["path".into()],
            rsegments: vec![],
            ..PromptConfig::default()
        };
        let mut f = facts(&cfg_plain, &cwd, None, None);
        f.color = true;
        assert_eq!(render_prompt(&f).left, "/tmp ");
        assert_eq!(render_indicator(&cfg_plain, 0, true), "» ");

        let cfg_min = PromptConfig {
            theme: Theme::Minimal,
            glyphs: Glyphs::Ascii,
            segments: vec!["path".into(), "exit".into()],
            rsegments: vec![],
            ..PromptConfig::default()
        };
        let mut f = facts(&cfg_min, &cwd, None, None);
        f.color = true;
        let colored = render_prompt(&f).left;
        assert!(colored.contains("\x1b[38;5;39m"), "{colored:?}");
        assert_eq!(strip_ansi(&colored).trim_end(), "/tmp ok 0");
    }

    #[test]
    fn indicators_are_colored_by_status() {
        let cfg = PromptConfig::default();
        let ok = render_indicator(&cfg, 0, true);
        assert!(ok.contains("38;5;70m"));
        assert!(strip_ansi(&ok) == "» ");
        let bad = render_indicator(&cfg, 1, true);
        assert!(bad.contains("38;5;203m"));
        let plain = render_indicator(&cfg, 1, false);
        assert_eq!(plain, "» ");
        let multi = render_multiline_indicator(&cfg, false);
        assert_eq!(multi, "… ");
        let search = render_history_indicator(&cfg, "git", false, true);
        assert!(search.contains("reverse-search: git"));
        assert!(render_history_indicator(&cfg, "zzz", true, false).contains("failing"));
        assert_eq!(render_transient(&cfg, 0, false), "» ");
    }

    #[test]
    fn path_shortening() {
        assert_eq!(
            shorten_path(Path::new("/home/reich"), Some("/home/reich")),
            "~"
        );
        assert_eq!(
            shorten_path(Path::new("/home/reich/Projects/rsh"), Some("/home/reich")),
            "~/Projects/rsh"
        );
        assert_eq!(
            shorten_path(
                Path::new("/home/reich/Projects/rsh/src/prompt/render.rs"),
                Some("/home/reich")
            ),
            "…/src/prompt/render.rs"
        );
        assert_eq!(shorten_path(Path::new("/etc"), None), "/etc");
        assert_eq!(shorten_path(Path::new("/a/b/c/d/e/f"), None), "…/d/e/f");
    }

    #[test]
    fn git_clean_and_detached_rendering() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["git".into()];
        cfg.rsegments = vec![];
        let cwd = PathBuf::from("/tmp");
        let clean = GitInfo {
            branch: "trunk".into(),
            ..GitInfo::default()
        };
        let f = facts(&cfg, &cwd, Some(&clean), None);
        assert_eq!(render_prompt(&f).left.trim_end(), "git:trunk");
        let detached = GitInfo {
            detached: true,
            oid: Some("abcdef0123456789".into()),
            conflicts: 2,
            staged: 1,
            ..GitInfo::default()
        };
        let f = facts(&cfg, &cwd, Some(&detached), None);
        assert_eq!(render_prompt(&f).left.trim_end(), "git:HEAD@abcdef0 +1 x2");
    }

    #[test]
    fn ssh_venv_jobs_and_battery_low() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["jobs".into(), "ssh".into(), "venv".into()];
        cfg.rsegments = vec!["battery".into()];
        let cwd = PathBuf::from("/tmp");
        let low = BatteryInfo {
            capacity: 9,
            status: "Discharging".into(),
            charging: false,
        };
        let mut f = facts(&cfg, &cwd, None, Some(&low));
        f.jobs = 3;
        f.ssh = true;
        f.venv = Some("proj");
        f.color = true;
        let rendered = render_prompt(&f);
        assert_eq!(strip_ansi(&rendered.left).trim_end(), "jobs 3 ssh (proj)");
        assert!(rendered.right.contains("38;5;203m"));
        assert!(strip_ansi(&rendered.right).contains("bat 9%"));
        // charging battery is rendered in the healthy colour
        let charging = BatteryInfo {
            capacity: 9,
            status: "Charging".into(),
            charging: true,
        };
        let mut f = facts(&cfg, &cwd, None, Some(&charging));
        f.color = true;
        assert!(render_prompt(&f).right.contains("38;5;76m"));
    }

    #[test]
    fn hostile_control_characters_cannot_leak_into_prompt() {
        let mut cfg = PromptConfig::default();
        cfg.glyphs = Glyphs::Ascii;
        cfg.segments = vec!["path".into()];
        cfg.rsegments = vec![];
        let evil = PathBuf::from("/tmp/evil\x1b[31mred\nline\u{7}");
        let git = GitInfo {
            branch: "main\x1b[2J".into(),
            ..GitInfo::default()
        };
        cfg.segments = vec!["path".into(), "git".into()];
        let f = facts(&cfg, &evil, Some(&git), None);
        // With colour disabled the prompt must contain no ESC at all: the
        // control bytes came from the path/branch and were neutralised.
        let plain = render_prompt(&f);
        assert!(!plain.left.contains('\x1b'), "{:?}", plain.left);
        assert!(!plain.left.contains('\n'), "{:?}", plain.left);
        assert!(
            plain.left.contains("evil?[31mred?line?"),
            "{:?}",
            plain.left
        );
        assert!(plain.left.contains("main?[2J"), "{:?}", plain.left);
        // With colour enabled only our own SGR sequences remain.
        let mut fc = facts(&cfg, &evil, Some(&git), None);
        fc.color = true;
        let colored = render_prompt(&fc);
        let stripped = strip_ansi(&colored.left);
        assert!(!stripped.contains('\x1b'), "{stripped:?}");
        assert!(!stripped.contains('\n'), "{stripped:?}");
    }

    #[test]
    fn width_and_duration_helpers() {
        assert_eq!(visible_width("\x1b[38;5;39mabc\x1b[0m"), 3);
        assert_eq!(strip_ansi("\x1b[1;38;5;203m✘\x1b[0m"), "✘");
        assert_eq!(format_duration(0.42), "0.42s");
        assert_eq!(format_duration(12.34), "12.34s");
        assert_eq!(format_duration(95.0), "1m35s");
        assert_eq!(format_duration(3725.0), "1h02m");
        let _ = Duration::from_secs(1);
    }
}
