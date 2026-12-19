use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteRemove {
    pub name: String,
}

impl Kind for RemoteRemove {
    fn name(&self) -> &'static str {
        "remote_remove"
    }

    fn key(&self) -> &str {
        &self.name
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: false,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "remote",
            many: "remotes",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
