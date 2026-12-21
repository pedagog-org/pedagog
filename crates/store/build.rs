// `sqlx::migrate!` embeds the migrations at compile time but can't watch the
// directory for new files: a new migration must rebuild this crate.
// Likewise `query!` reads the workspace's `.sqlx/` cache without telling cargo,
// so a regenerated cache file (e.g. a new `nullable`) must rebuild it too.
// Relative paths are from this crate's directory.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=../../.sqlx");
}
