//! `home_spelled` writes the home as a path. Its own test binary: it sets
//! `FANTASTIC_HOME` for the process.

use fantastic_kernel::bootstrap::home_spelled;

#[test]
fn the_home_is_spelled_absolute_folded_or_with_its_tilde() {
    std::env::remove_var("FANTASTIC_HOME");
    assert_eq!(home_spelled().unwrap(), "~/.fantastic");
    std::env::set_var("FANTASTIC_HOME", "/data/a/../h/./x");
    assert_eq!(home_spelled().unwrap(), "/data/h/x");
    std::env::set_var("FANTASTIC_HOME", "rel");
    let want = std::env::current_dir().unwrap().join("rel");
    assert_eq!(home_spelled().unwrap(), want.to_string_lossy());
}
