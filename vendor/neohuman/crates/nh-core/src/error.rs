use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid glTF: {0}")]
    Gltf(String),

    #[error("skeleton error: {0}")]
    Skeleton(String),

    #[error("mesh error: {0}")]
    Mesh(String),

    #[error("animation error: {0}")]
    Anim(String),

    #[error("{0}")]
    Msg(String),
}

impl Error {
    pub fn msg(s: impl Into<String>) -> Self {
        Error::Msg(s.into())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
