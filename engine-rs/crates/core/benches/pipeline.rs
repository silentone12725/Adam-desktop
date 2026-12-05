//! Ports of the Go pipeline benchmarks (`BenchmarkRunNoStages`, `OneStage`, `ThreeStages`, `Run1MB`):
//! a 1 MiB payload through zero, one and three copying stages. Run with `cargo bench -p bad-apple-core`.

use std::io::{Read, Write};
use std::sync::Arc;

use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{Source, Stage, Stream, run};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};

struct Fixed(Vec<u8>);
impl Source for Fixed {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> anyhow::Result<()> {
        ctx.check()?;
        w.write_all(&self.0)?;
        Ok(())
    }
}

struct Copy;
impl Stage for Copy {
    fn process(&self, _: &Context, r: &mut dyn Read, w: &mut dyn Write) -> anyhow::Result<()> {
        let mut data = Vec::new();
        r.read_to_end(&mut data)?;
        w.write_all(&data)?;
        Ok(())
    }
}

fn payload() -> Vec<u8> {
    (0..1usize << 20).map(|i| i as u8).collect()
}

fn bench(c: &mut Criterion) {
    let mut g = c.benchmark_group("pipeline_run");
    g.throughput(Throughput::Bytes(1 << 20));
    for (name, stages) in [("no_stages", 0usize), ("one_stage", 1), ("three_stages", 3)] {
        let stream = Stream {
            stages: (0..stages).map(|_| Arc::new(Copy) as Arc<dyn Stage>).collect(),
            ..Stream::new(Arc::new(Fixed(payload())))
        };
        g.bench_function(name, |b| {
            b.iter(|| {
                let mut dst = Vec::new();
                run(&Context::background(), &stream, &mut dst).unwrap();
                dst
            })
        });
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
