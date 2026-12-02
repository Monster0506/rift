#[path = "src/plugin/api_render.rs"]
mod api_render;
#[path = "src/plugin/api_table.rs"]
mod api_table;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/plugin/api_table.rs");
    println!("cargo:rerun-if-changed=src/plugin/api_types.lua");
    println!("cargo:rerun-if-changed=src/plugin/api_render.rs");
    let types = std::fs::read_to_string("src/plugin/api_types.lua").expect("read api_types.lua");
    let rendered = api_render::render(&types, api_table::FUNCTIONS);
    std::fs::create_dir_all("types").expect("create types/");
    if std::fs::read_to_string("types/rift.d.lua").ok().as_deref() != Some(rendered.as_str()) {
        std::fs::write("types/rift.d.lua", rendered).expect("write types/rift.d.lua");
    }
}
