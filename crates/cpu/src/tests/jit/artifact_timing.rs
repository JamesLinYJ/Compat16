//! Separate first use from steady execution. A previously compiled in-memory
//! artifact still needs IR construction, cache lookup, linking and validation.
//! No filesystem, DPAPI, application startup or standalone AOT backend here.
use super::{ExecutionEngine, GuestMemory, PhysAddr, plain_loop};
use crate::{JitArtifact, JitArtifactStore};
use std::{
    collections::HashMap,
    hint::black_box,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Default)]
struct Store(Mutex<HashMap<[u8; 32], JitArtifact>>);

impl JitArtifactStore for Store {
    fn load(&self, key: &[u8; 32]) -> Option<JitArtifact> {
        self.0.lock().unwrap().get(key).cloned()
    }

    fn store(&self, artifact: &JitArtifact) -> bool {
        self.0
            .lock()
            .unwrap()
            .insert(*artifact.key(), artifact.clone());
        true
    }
}

#[test]
#[ignore = "explicit cold, serialized and resident JIT loop timings"]
fn artifact_startup_measurement() {
    const BUDGET: u32 = 252;
    const CALLS: u32 = 2048;
    const SAMPLES: usize = 21;
    let (mut interpreter, mut memory) = plain_loop(ExecutionEngine::Interpreter);
    // Unconditional backedge. One identical budget per invocation, even at CX wrap.
    memory.write(PhysAddr(8), &[0xeb, 0xf6]).unwrap();
    let first_input = interpreter.regs.clone();
    for _ in 0..BUDGET {
        interpreter.step(&mut memory).unwrap();
    }
    let store = Arc::new(Store::default());
    let mut times = [[0u128; SAMPLES]; 4];
    for sample in 0..=SAMPLES {
        let mut final_state = None;
        // Sample zero also generates the artifacts, outside all reported timings.
        for mode in if sample % 2 == 0 { [0, 1] } else { [1, 0] } {
            let (mut cpu, _) = plain_loop(ExecutionEngine::Interpreter);
            cpu.set_execution_engine(ExecutionEngine::Jit);
            if mode == 1 || sample == 0 {
                cpu.set_jit_artifact_store(Some(store.clone()));
            }
            assert_eq!(cpu.regs, first_input);
            let start = Instant::now();
            let mut attempts = 0;
            let retired = loop {
                attempts += 1;
                assert!(attempts <= 64);
                if let Some(n) = cpu.try_run_integer_loop(&memory, BUDGET).unwrap() {
                    break n;
                }
            };
            let first = start.elapsed().as_nanos();
            assert_eq!(retired, BUDGET);
            assert_eq!(cpu.regs, interpreter.regs);
            let stats = cpu.jit_statistics();
            assert_eq!(stats.failures, 0);
            assert_eq!(stats.persistent_hits > 0, mode == 1);
            if sample == 0 && mode == 0 {
                assert!(stats.persistent_writes > 0);
            }
            let start = Instant::now();
            let mut count = 0;
            for _ in 0..CALLS {
                count += black_box(cpu.try_run_integer_loop(&memory, BUDGET).unwrap().unwrap());
            }
            let steady = start.elapsed().as_nanos();
            assert_eq!(count, BUDGET * CALLS);
            if let Some(previous) = &final_state {
                assert_eq!(previous, &cpu.regs);
            }
            final_state = Some(cpu.regs);
            if sample > 0 {
                times[mode][sample - 1] = first;
                times[2 + mode][sample - 1] = steady;
            }
        }
    }
    let [cold, cached, hot, restored] = times.map(|mut samples| {
        samples.sort_unstable();
        samples[SAMPLES / 2]
    });
    eprintln!(
        "JIT_ARTIFACT steps={BUDGET} samples={SAMPLES} first_ns={cold} cached_ns={cached} \
         warm_ns={:.2} restored_warm_ns={:.2} first_ratio={:.2}",
        hot as f64 / f64::from(CALLS),
        restored as f64 / f64::from(CALLS),
        cold as f64 / cached as f64,
    );
}
