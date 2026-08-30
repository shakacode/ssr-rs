use bytes::Bytes;

use crate::error::RenderingError;

pub(crate) type ChunkStream = tokio_stream::wrappers::ReceiverStream<Result<Bytes, RenderingError>>;
