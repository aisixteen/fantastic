//! Where the user's home is, read from the environment. A process of its own: it sets the
//! variables every other test of the crate would see.

use std::path::PathBuf;

use fantastic_user_home_store::{home_dir_from_env, HOME_VAR};

/// The variable that names the user's own folder.
const USER_HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// `FANTASTIC_HOME` is the home as written, else `.fantastic` in the user's folder; an empty
/// variable is none, and with neither the refusal names both, never a guess.
#[test]
fn the_home_is_the_variable_else_the_users_folder_else_refused() {
    let users = PathBuf::from("users").join("me");
    std::env::set_var(USER_HOME, &users);
    std::env::set_var(HOME_VAR, "elsewhere");
    assert_eq!(home_dir_from_env(), Ok(PathBuf::from("elsewhere")));
    std::env::set_var(HOME_VAR, "");
    assert_eq!(home_dir_from_env(), Ok(users.join(".fantastic")));
    std::env::remove_var(HOME_VAR);
    assert_eq!(home_dir_from_env(), Ok(users.join(".fantastic")));
    let none = Err(format!(
        "neither FANTASTIC_HOME nor {USER_HOME} is set — no home dir"
    ));
    std::env::set_var(USER_HOME, "");
    assert_eq!(home_dir_from_env(), none);
    std::env::remove_var(USER_HOME);
    assert_eq!(home_dir_from_env(), none);
}
