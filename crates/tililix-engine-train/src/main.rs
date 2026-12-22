//! Feeds terminal output to the engine through its product API.
//!
//! `scripts/pgo.sh` runs it instrumented to record the profile the release build is
//! optimised with. Without arguments the input is [`corpus::sections`], generated in code so
//! a build depends on no recorded output; with file arguments it feeds those files instead,
//! to time the profile-guided build against libghostty.
#![forbid(unsafe_code)]

mod corpus;

use tililix_engine_train::feed;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<_> = std::env::args_os().skip(1).collect();
    if paths.is_empty() {
        for section in corpus::sections() {
            feed(&section)?;
        }
    }
    for path in paths {
        feed(&std::fs::read(path)?)?;
    }
    Ok(())
}
