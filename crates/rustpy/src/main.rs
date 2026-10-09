fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    rustpy_ui::run(std::env::args().skip(1).collect())
}
