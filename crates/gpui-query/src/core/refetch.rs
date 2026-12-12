use serde::{Deserialize, Serialize};

/// `QueryOptions::refetch_on_mount` consumes this trigger; `refetch_on_window_focus`
/// and `refetch_on_reconnect` remain reserved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefetchTrigger {
    #[default]
    Always,
    IfStale,
    Never,
}

impl RefetchTrigger {
    pub fn label(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::IfStale => "If stale",
            Self::Never => "Never",
        }
    }
}
