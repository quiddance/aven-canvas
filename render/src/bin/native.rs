use canvas_render::Benchmark;

fn main() -> Result<(), String> {
    pollster::block_on(async {
        let mut bench = Benchmark::create().await?;
        let folder = std::env::args_os().nth(1).ok_or("missing output folder")?;
        for i in 0..bench.cases() {
            println!("{}", bench.run(i).await?);
            std::fs::write(
                std::path::Path::new(&folder).join(format!("{i}.rgba")),
                bench.pixels().await?,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}
