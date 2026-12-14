pub fn reached() {}
#[cfg(any(test, feature = "test-support"))]
pub fn echo_script() {
    let x = 1;
}
#[cfg(test)] const SEND_TIMEOUT: u32 = 5;
pub fn after_the_const() {
    let y = 2;
}
#[cfg(test)]
mod tests {
    pub fn in_tests() {
        let z = 3;
    }
}
pub fn after_mod() -> Result<(), ()> {
    Err(())
}
