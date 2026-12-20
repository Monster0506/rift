use super::*;

mod common;

#[cfg(all(feature = "treesitter", feature = "plugins"))]
mod bench_harness;
mod buffer_nav_tests;
#[cfg(feature = "plugins")]
mod change_event_tests;
mod clipboard_panel_tests;
mod clipboard_preview_tests;
mod directory_target_tests;
mod display_map_tests;
mod editor_lsp_tests;
mod editor_paste_tests;
mod esc_cursor_tests;
mod explorer_edit_tests;
mod explorer_preview_tests;
mod ghost_cut_tests;
mod key_input_tests;
mod mark_tests;
mod motion_tests;
mod normal_cursor_tests;
mod operator_tests;
#[cfg(feature = "plugins")]
mod plugin_any_buffer_tests;
#[cfg(feature = "plugins")]
mod plugin_byte_column_tests;
#[cfg(feature = "plugins")]
mod plugin_clipboard_tests;
#[cfg(feature = "plugins")]
mod plugin_edit_tests;
#[cfg(feature = "plugins")]
mod plugin_event_tests;
#[cfg(feature = "plugins")]
mod plugin_history_tests;
#[cfg(feature = "plugins")]
mod plugin_identity_tests;
#[cfg(feature = "plugins")]
mod plugin_job_handle_tests;
#[cfg(feature = "plugins")]
mod plugin_job_tests;
#[cfg(feature = "plugins")]
mod plugin_keymap_tests;
#[cfg(feature = "plugins")]
mod plugin_loading_tests;
#[cfg(all(feature = "plugins", feature = "lsp"))]
mod plugin_lsp_tests;
#[cfg(feature = "plugins")]
mod plugin_map_options_tests;
#[cfg(feature = "plugins")]
mod plugin_motion_tests;
#[cfg(feature = "plugins")]
mod plugin_register_tests;
#[cfg(feature = "plugins")]
mod plugin_search_tests;
#[cfg(feature = "plugins")]
mod plugin_settings_tests;
#[cfg(feature = "plugins")]
mod plugin_sync_tests;
#[cfg(all(feature = "plugins", feature = "terminal_emulation"))]
mod plugin_term_tests;
#[cfg(feature = "plugins")]
mod plugin_timer_tests;
#[cfg(all(feature = "treesitter", feature = "plugins"))]
mod plugin_treesitter_tests;
#[cfg(feature = "plugins")]
mod plugin_ui_tests;
mod region_bank_ops_tests;
mod region_bank_selection_tests;
mod register_kind_tests;
mod register_tests;
mod row_frame_tests;
#[cfg(feature = "plugins")]
mod save_hook_tests;
mod save_tests;
mod scroll_blit_tests;
mod surround_tests;
#[cfg(feature = "treesitter")]
mod syntax_treesitter_tests;
mod visual_mode_tests;
mod visual_replace_tests;
mod window_split_tests;
