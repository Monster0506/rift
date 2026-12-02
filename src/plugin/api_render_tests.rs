use super::api_render::render;
use super::api_table::FUNCTIONS;

#[test]
fn the_checked_in_header_matches_what_the_build_renders() {
    let rendered = render(include_str!("api_types.lua"), FUNCTIONS);
    assert_eq!(
        rendered,
        include_str!("../../types/rift.d.lua"),
        "types/rift.d.lua is stale; run cargo build to regenerate it"
    );
}
