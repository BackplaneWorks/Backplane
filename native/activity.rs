//! A logical drawer can span several bounded history pages. Retain counts and
//! the first few tool names so their headers can be combined without parsing
//! display text or sending the closed drawer's contents to the client.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Summary {
    pub thinking: bool,
    pub calls: usize,
    pub steps: usize,
    pub steers: usize,
    pub names: Vec<String>,
    pub running: Option<String>,
}

impl Summary {
    pub fn name(&mut self, name: String) {
        if self.names.len() < 4 && !self.names.contains(&name) {
            self.names.push(name);
        }
    }

    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.thinking { parts.push("thinking".to_owned()); }
        if self.calls > 0 {
            let n = self.calls;
            parts.push(format!("{n} tool {}", if n == 1 { "call" } else { "calls" }));
            if self.running.is_none() && !self.names.is_empty() {
                let mut names = self.names[..self.names.len().min(3)].join(", ");
                if self.names.len() > 3 { names.push_str(", …"); }
                parts.push(names);
            }
        }
        if self.steps > 0 {
            let n = self.steps;
            parts.push(format!("{n} design {}", if n == 1 { "change" } else { "changes" }));
        }
        if self.steers > 0 {
            let n = self.steers;
            parts.push(format!("{n} {}", if n == 1 { "steer" } else { "steers" }));
        }
        if let Some(what) = &self.running { parts.push(format!("running: {what}")); }
        parts.join(" · ")
    }
}
