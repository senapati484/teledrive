//! Native, local-only backup metadata and bounded, inert content preview helpers.
//! Based on TeleDrive (GPL-3.0); see NOTES.md for compatibility and limits.
#![forbid(unsafe_code)]
pub mod archive;
pub mod backup;
pub mod preview;
pub mod schedule;

pub(crate) fn invalid(msg: impl ToString) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, msg.to_string())
}
