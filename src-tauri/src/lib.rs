use flow_core::NodeDescriptor;

/// Node types the palette can offer.
#[tauri::command]
fn node_catalog() -> Vec<NodeDescriptor> {
    flow_nodes::catalog()
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![node_catalog])
        .run(tauri::generate_context!())
        .expect("error while running Minicoder");
}
