// The metadata planner is independent of D3D12. Run its real worker tests on
// Linux as well; the Windows crate already owns the same unit test module.
#[cfg(not(windows))]
#[path = "../src/host/decl_plan.rs"]
mod decl_plan;
