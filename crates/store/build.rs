// `sqlx::migrate!` embeds the migrations at compile time but can't watch the
// directory for new files: a new migration must rebuild this crate.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
