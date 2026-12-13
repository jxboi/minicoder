//! People (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1): the People page,
//! **Forget this person** and the customer ID format in Settings; and the
//! Lists page (Phase 2).

use flow_app::lists::{List, ListRule, Lists, Member, MemberChange, MemberResult, Who};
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

#[tauri::command]
pub async fn lists_list(lists: State<'_, Lists>) -> CmdResult<Vec<List>> {
    lists.list().await
}

#[tauri::command]
pub async fn list_get(lists: State<'_, Lists>, id: String) -> CmdResult<List> {
    lists.get(&id).await
}

#[tauri::command]
pub async fn list_save(
    lists: State<'_, Lists>,
    id: Option<String>,
    name: String,
    ordered: bool,
) -> CmdResult<List> {
    lists.save(id, name, ordered).await
}

#[tauri::command]
pub async fn list_delete(lists: State<'_, Lists>, id: String) -> CmdResult<()> {
    lists.delete(&id).await
}

#[tauri::command]
pub async fn list_members(
    lists: State<'_, Lists>,
    id: String,
    all: bool,
) -> CmdResult<Vec<Member>> {
    lists.members(&id, all).await
}

#[tauri::command]
pub async fn list_add(lists: State<'_, Lists>, id: String, who: Who) -> CmdResult<MemberResult> {
    lists.add(&id, who).await
}

#[tauri::command]
pub async fn list_remove(
    lists: State<'_, Lists>,
    id: String,
    person_id: String,
) -> CmdResult<Option<MemberResult>> {
    lists.remove(&id, &person_id).await
}

#[tauri::command]
pub async fn list_move(
    lists: State<'_, Lists>,
    id: String,
    person_id: String,
    position: i64,
) -> CmdResult<Vec<Member>> {
    lists.move_member(&id, &person_id, position).await
}

#[tauri::command]
pub async fn list_history(
    lists: State<'_, Lists>,
    id: String,
    person_id: Option<String>,
) -> CmdResult<Vec<MemberChange>> {
    lists.history(&id, person_id).await
}

#[tauri::command]
pub async fn list_rule_save(
    lists: State<'_, Lists>,
    id: String,
    rule: Option<ListRule>,
) -> CmdResult<List> {
    lists.save_rule(&id, rule).await
}
