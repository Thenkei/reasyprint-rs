//! AWS Lambda custom runtime (`provided.al2023`) for reasyprint: the
//! executable Lambda starts is this `bootstrap`. One renderer is created per
//! execution environment, before the first invocation, so that later
//! invocations reuse its parsed fonts. See `handler.rs` for the event shapes.

mod handler;

use std::path::PathBuf;

use lambda_runtime::{Error, LambdaEvent, service_fn};
use serde_json::Value;

use handler::{Handler, Request};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let root =
        std::env::var_os("LAMBDA_TASK_ROOT").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let handler: &'static Handler = Box::leak(Box::new(Handler::new(root)));
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        let request: Request = serde_json::from_value(event.payload)?;
        handler.handle(request).map_err(Error::from)
    }))
    .await
}
