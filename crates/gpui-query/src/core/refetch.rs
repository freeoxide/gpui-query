use serde::{Deserialize, Serialize};

/// Consumed by `QueryOptions::refetch_on_mount`.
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
