//! People and their customer IDs (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1):
//! the **People** page and **Forget this person**.

pub use flow_store::people::{
    CustomerIdFormat, ForgetCounts, MatchBy, PeopleSettings, Person, PersonDetail, PersonRecord,
};

use crate::db::{AppResult, Db};

/// The people service.
#[derive(Clone)]
pub struct People {
    db: Db,
}

impl People {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    /// People, newest first, matching `search` when given.
    pub async fn list(&self, search: Option<String>) -> AppResult<Vec<Person>> {
        self.db.call(move |s| s.people(search.as_deref())).await
    }

    /// A person (by id or customer ID) with their records across forms.
    pub async fn get(&self, id: &str) -> AppResult<PersonDetail> {
        let id = id.to_string();
        self.db.call(move |s| s.person_detail(&id)).await
    }

    /// What **Forget this person** would wipe, for its confirmation.
    pub async fn forget_preview(&self, id: &str) -> AppResult<ForgetCounts> {
        let id = id.to_string();
        self.db.call(move |s| s.forget_preview(&id)).await
    }

    /// Forgets the person everywhere the app keeps them. Can't be undone.
    pub async fn forget(&self, id: &str) -> AppResult<ForgetCounts> {
        let id = id.to_string();
        self.db.call(move |s| s.forget_person(&id)).await
    }

    pub async fn customer_id_format(&self) -> AppResult<CustomerIdFormat> {
        self.db.call(|s| s.customer_id_format()).await
    }

    /// Sets how customer IDs look, before the first is given out.
    pub async fn save_customer_id_format(
        &self,
        prefix: String,
        width: u32,
    ) -> AppResult<CustomerIdFormat> {
        self.db
            .call(move |s| s.save_customer_id_format(&prefix, width))
            .await
    }
}
