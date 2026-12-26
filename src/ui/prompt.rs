//! Reedline `Prompt` backed by the shared async prompt snapshot.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use reedline::{Prompt, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus};

use crate::prompt::render::{
    render_history_indicator, render_indicator, render_multiline_indicator, render_prompt,
};
use crate::prompt::worker::PromptShared;

pub struct RshPrompt {
    shared: Arc<Mutex<PromptShared>>,
    /// When true this instance is used by reedline as the transient prompt.
    transient: bool,
}

impl RshPrompt {
    pub fn new(shared: Arc<Mutex<PromptShared>>, transient: bool) -> Self {
        Self { shared, transient }
    }

    fn lock_shared(&self) -> std::sync::MutexGuard<'_, PromptShared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Prompt for RshPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        let s = self.lock_shared();
        if self.transient && s.config.transient {
            return Cow::Borrowed("");
        }
        Cow::Owned(render_prompt(&s.facts()).left)
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        let s = self.lock_shared();
        if self.transient && s.config.transient {
            return Cow::Borrowed("");
        }
        Cow::Owned(render_prompt(&s.facts()).right)
    }

    fn render_prompt_indicator(&self, _prompt_mode: PromptEditMode) -> Cow<'_, str> {
        let s = self.lock_shared();
        Cow::Owned(render_indicator(&s.config, s.last_status, s.color))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        let s = self.lock_shared();
        Cow::Owned(render_multiline_indicator(&s.config, s.color))
    }

    fn render_prompt_history_search_indicator(
        &self,
        history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        let s = self.lock_shared();
        let failing = matches!(history_search.status, PromptHistorySearchStatus::Failing);
        Cow::Owned(render_history_indicator(
            &s.config,
            &history_search.term,
            failing,
            s.color,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::worker::PromptUpdater;

    fn shared() -> Arc<Mutex<PromptShared>> {
        PromptUpdater::spawn(reedline::RepaintSignal::default()).handle()
    }

    #[test]
    fn prompt_trait_renders_from_shared_snapshot() {
        let shared = shared();
        {
            let mut s = shared.lock().unwrap();
            s.config.glyphs = crate::prompt::Glyphs::Ascii;
            s.config.segments = vec!["user".into(), "path".into()];
            s.config.rsegments = vec![];
            s.config.symbol = "λ".into();
            s.user = "reich".into();
            s.host = "box".into();
            s.home = Some("/home/reich".into());
            s.cwd = std::path::PathBuf::from("/home/reich/Projects/rsh");
            s.last_status = 0;
            s.color = false;
        }
        let p = RshPrompt::new(shared.clone(), false);
        assert_eq!(p.render_prompt_left(), "reich@box ~/Projects/rsh ");
        assert_eq!(p.render_prompt_right(), "");
        assert_eq!(p.render_prompt_indicator(PromptEditMode::Default), "λ ");
        assert_eq!(p.render_prompt_multiline_indicator(), "> ");
        let hs = PromptHistorySearch::new(PromptHistorySearchStatus::Passing, "git".into());
        let indicator = p.render_prompt_history_search_indicator(hs);
        assert!(indicator.contains("reverse-search: git"));
    }

    #[test]
    fn transient_prompt_collapses_only_when_enabled() {
        let shared = shared();
        {
            let mut s = shared.lock().unwrap();
            s.config.segments = vec!["user".into()];
            s.config.rsegments = vec![];
            s.config.symbol = ">".into();
            s.user = "u".into();
            s.host = "h".into();
            s.color = false;
        }
        let transient = RshPrompt::new(shared.clone(), true);
        // transient disabled: behaves exactly like the normal prompt
        assert_eq!(transient.render_prompt_left(), "u@h ");
        {
            let mut s = shared.lock().unwrap();
            s.config.transient = true;
        }
        assert_eq!(transient.render_prompt_left(), "");
        assert_eq!(transient.render_prompt_right(), "");
        assert_eq!(
            transient.render_prompt_indicator(PromptEditMode::Default),
            "> "
        );
        // The normal prompt instance is unaffected by the transient flag.
        let normal = RshPrompt::new(shared.clone(), false);
        assert_eq!(normal.render_prompt_left(), "u@h ");
        assert_eq!(shared.lock().unwrap().last_status, 0);
    }
}
