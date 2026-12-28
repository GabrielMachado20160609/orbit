/// Why an update did not go through. [`UpdateError::code`] is what paired devices receive, so no
/// local path or operating system message ever leaves the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    #[error("could not reach the release server")]
    Offline,
    #[error("the release has no signed file for this platform")]
    NoAsset,
    #[error("the signature of the release is not valid")]
    Signature,
    #[error("the downloaded file is not the published one")]
    Checksum,
    #[error("the signed files belong to another version")]
    VersionMismatch,
    #[error("could not write the downloaded file")]
    Disk,
    #[error("could not install the new version")]
    Install,
    #[error("the new version did not start and the previous one was restored")]
    RolledBack,
}

impl UpdateError {
    const ALL: [Self; 8] = [
        Self::Offline,
        Self::NoAsset,
        Self::Signature,
        Self::Checksum,
        Self::VersionMismatch,
        Self::Disk,
        Self::Install,
        Self::RolledBack,
    ];

    /// Stable code of the remote protocol (`SelfUpdatePhase::Failed`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::NoAsset => "no_asset",
            Self::Signature => "signature",
            Self::Checksum => "checksum",
            Self::VersionMismatch => "version_mismatch",
            Self::Disk => "disk",
            Self::Install => "install",
            Self::RolledBack => "rolled_back",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|error| error.code() == code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_are_unique() {
        for error in UpdateError::ALL {
            assert_eq!(UpdateError::from_code(error.code()), Some(error));
        }
        assert_eq!(UpdateError::from_code("/home/me"), None);
    }
}
