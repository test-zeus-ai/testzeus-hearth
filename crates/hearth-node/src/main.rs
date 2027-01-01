//! The `hearth-node` program; see the library for what it does.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    hearth_node::run().await
}
