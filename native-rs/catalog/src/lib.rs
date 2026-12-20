//! TeleDrive wire catalog, pure local drive operations, and an adapter-based
//! publication protocol. A missing remote index does not mean an empty drive.
mod commit;
mod drive;
mod model;
mod wire;
pub use commit::*;
pub use drive::*;
pub use model::*;
pub use wire::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub &'static str);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}
