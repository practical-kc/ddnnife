use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use ddnnife::Ddnnf;
use ddnnife_bdnnf::FromBDNNFFile;
use std::{hint::black_box, path::Path};

static BENCHMARKS: [(&str, &str); 1] = [("circuit.bdnnf", "circuit")];

fn benchmark(c: &mut Criterion) {
    let mut group = c.benchmark_group("load");
    group.sampling_mode(SamplingMode::Flat);

    let data_dir = Path::new("tests/data");

    for (path, name) in BENCHMARKS {
        let path = &data_dir.join(path);
        group.bench_function(name, |bencher| {
            bencher.iter(|| Ddnnf::from_bdnnf_file(black_box(path)))
        });
    }

    group.finish();
}

criterion_group!(benches, benchmark);
criterion_main!(benches);
