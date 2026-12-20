//! The worker process for the tests. In the product, `mush worker` does this.
fn main() -> anyhow::Result<()> {
    mush_ops::worker::run()
}
