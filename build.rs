include!("src/plugin/api_decl.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/plugin/api_decl.rs");
    let rendered = render_d_lua();
    std::fs::create_dir_all("types").expect("create types/");
    if std::fs::read_to_string("types/rift.d.lua").ok().as_deref() != Some(rendered.as_str()) {
        std::fs::write("types/rift.d.lua", rendered).expect("write types/rift.d.lua");
    }
}
