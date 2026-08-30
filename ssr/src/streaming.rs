use bytes::Bytes;

use crate::error::RenderingError;

pub(crate) type ChunkStream =
    tokio_stream::wrappers::UnboundedReceiverStream<Result<Bytes, RenderingError>>;
