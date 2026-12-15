//! Positive, current, per-holder refs: `click` and `set_value` accept only a ref the current holder's latest read of
//! a surface (a window, or the menubar projection) emitted on the current helper link and driver session. Anything
//! older, guessed, foreign, stripped or from before a restart is refused; the helper refuses a ref sent for any
//! driver session but the one that read it.
use anyhow::{Result, bail};
use std::collections::{HashMap, VecDeque};

/// The most surfaces one holder keeps refs for; the oldest is forgotten (its refs then fail closed).
const SURFACES: usize = 16;

/// What a menubar ref presses: the projection's only two items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    New,
    /// Quit `app`: only ever the one running process `pid` its read was bound to, never matched by name.
    Quit {
        app: String,
        pid: i32,
    },
}

#[derive(Default)]
pub(super) struct Refs {
    /// The holder, generation and driver session the refs belong to; another of any voids them all.
    owner: Option<(String, String, String)>,
    surfaces: VecDeque<(String, HashMap<String, Option<Menu>>)>,
}

impl Refs {
    /// The refs `holder`'s latest read of `surface` in driver session `driver` emitted, replacing that surface's
    /// earlier ones.
    pub(super) fn remember(
        &mut self,
        holder: &str,
        generation: &str,
        driver: &str,
        surface: String,
        refs: HashMap<String, Option<Menu>>,
    ) {
        let owner = (holder.to_owned(), generation.to_owned(), driver.to_owned());
        if self.owner.as_ref() != Some(&owner) {
            self.surfaces.clear();
            self.owner = Some(owner);
        }
        self.surfaces.retain(|(s, _)| *s != surface);
        self.surfaces.push_back((surface, refs));
        while self.surfaces.len() > SURFACES {
            self.surfaces.pop_front();
        }
    }

    /// The ref `ref_id` if `holder`'s current reads emitted it, and what it presses in the menubar.
    pub(super) fn check(&self, holder: &str, generation: &str, ref_id: &str) -> Result<Option<Menu>> {
        let current = self.owner.as_ref().is_some_and(|(h, g, _)| h == holder && g == generation);
        let found = self.surfaces.iter().find_map(|(_, refs)| refs.get(ref_id));
        match found {
            Some(menu) if current => Ok(menu.clone()),
            _ => bail!("That ref_id isn't from your latest read of the window. Re-read the window first."),
        }
    }

    /// The driver session the current refs were read in: a ref action goes only to that session.
    pub(super) fn driver(&self) -> Option<&str> {
        self.owner.as_ref().map(|(_, _, d)| d.as_str())
    }

    /// `holder` ended: nothing it read stays usable.
    pub(super) fn end(&mut self, holder: &str) {
        if self.owner.as_ref().is_some_and(|(h, _, _)| h == holder) {
            self.owner = None;
            self.surfaces.clear();
        }
    }
}

#[cfg(test)]
mod tests;
