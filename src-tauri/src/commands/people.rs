//! People (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1): the People page,
//! **Forget this person** and the customer ID format in Settings.

use flow_app::people::{CustomerIdFormat, ForgetCounts, People, Person, PersonDetail};
use tauri::State;

use crate::CmdResult;

#[tauri::command]
pub async fn people_list(
    people: State<'_, People>,
    search: Option<String>,
) -> CmdResult<Vec<Person>> {
    people.list(search).await
}

#[tauri::command]
pub async fn person_get(people: State<'_, People>, id: String) -> CmdResult<PersonDetail> {
    people.get(&id).await
}

#[tauri::command]
pub async fn person_forget_preview(
    people: State<'_, People>,
    id: String,
) -> CmdResult<ForgetCounts> {
    people.forget_preview(&id).await
}

#[tauri::command]
pub async fn person_forget(people: State<'_, People>, id: String) -> CmdResult<ForgetCounts> {
    people.forget(&id).await
}

#[tauri::command]
pub async fn customer_id_format(people: State<'_, People>) -> CmdResult<CustomerIdFormat> {
    people.customer_id_format().await
}

#[tauri::command]
pub async fn customer_id_format_save(
    people: State<'_, People>,
    prefix: String,
    width: u32,
) -> CmdResult<CustomerIdFormat> {
    people.save_customer_id_format(prefix, width).await
}
