// SPDX-License-Identifier: MIT OR Apache-2.0
// Backplane's patch, see PATCH.md.

#[cfg(not(feature = "std"))]
use alloc::vec::Vec;

use crate::{Font, HashMap};

/// Plans kept. A session uses some tens; a character no font has tries every installed font, some hundreds.
const SHAPE_PLANS: usize = 1024;

struct Plan {
    direction: rustybuzz::Direction,
    script: rustybuzz::Script,
    language: Option<rustybuzz::Language>,
    features: Vec<rustybuzz::Feature>,
    plan: rustybuzz::ShapePlan,
}

/// The shape plans built so far, by font; all dropped when there are too many. The font and the fields of [`Plan`] beside the plan
/// are all that [`rustybuzz::ShapePlan::new`] reads; the face behind a font id never changes.
pub(crate) struct ShapePlanCache {
    plans: HashMap<fontdb::ID, Vec<Plan>>,
    kept: usize,
    limit: usize,
    pub(crate) built: usize,
}

impl Default for ShapePlanCache {
    fn default() -> Self {
        Self {
            plans: HashMap::default(),
            kept: 0,
            limit: SHAPE_PLANS,
            built: 0,
        }
    }
}

impl ShapePlanCache {
    pub(crate) fn set_limit(&mut self, limit: usize) {
        *self = Self {
            limit,
            built: self.built,
            ..Self::default()
        };
    }

    pub(crate) fn get(
        &mut self,
        font: &Font,
        buffer: &rustybuzz::UnicodeBuffer,
        features: &[rustybuzz::Feature],
    ) -> &rustybuzz::ShapePlan {
        let (direction, script, language) =
            (buffer.direction(), buffer.script(), buffer.language());
        if self.limit == 0 {
            self.plans.clear();
        }
        let found = self.plans.get(&font.id()).and_then(|plans| {
            plans.iter().position(|p| {
                p.script == script
                    && p.direction == direction
                    && p.language == language
                    && p.features == features
            })
        });
        if found.is_none() {
            if self.kept >= self.limit {
                self.plans.clear();
                self.kept = 0;
            }
            self.kept += 1;
            self.built += 1;
        }
        let plans = self.plans.entry(font.id()).or_default();
        let at = found.unwrap_or_else(|| {
            let plan = rustybuzz::ShapePlan::new(
                font.rustybuzz(),
                direction,
                Some(script),
                language.as_ref(),
                features,
            );
            plans.push(Plan {
                direction,
                script,
                language,
                features: features.to_vec(),
                plan,
            });
            plans.len() - 1
        });
        &plans[at].plan
    }
}
