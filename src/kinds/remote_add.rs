use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteAdd {
    pub name: String,
    pub url: String,
}

impl Kind for RemoteAdd {
    fn name(&self) -> &'static str {
        "remote_add"
    }

    fn key(&self) -> &str {
        &self.name
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "remote",
            many: "remotes",
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
