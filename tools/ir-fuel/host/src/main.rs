use wasmtime::*;
fn main() {
    let path = std::env::args().nth(1).expect("wasm path");
    let mut cfg = Config::new();
    cfg.consume_fuel(true);
    let engine = Engine::new(&cfg).unwrap();
    let module = Module::from_file(&engine, &path).unwrap();
    if std::env::var("PERCASE").is_ok() {
        let mut store = Store::new(&engine, ());
        store.set_fuel(u64::MAX).unwrap();
        let inst = Instance::new(&mut store, &module, &[]).unwrap();
        inst.get_typed_func::<(), ()>(&mut store, "prep").unwrap().call(&mut store, ()).unwrap();
        for (n, f) in [("a_cases", "run_a_case"), ("b_cases", "run_b_case")] {
            let k = inst.get_typed_func::<(), u32>(&mut store, n).unwrap().call(&mut store, ()).unwrap();
            let run = inst.get_typed_func::<u32, u64>(&mut store, f).unwrap();
            for i in 0..k {
                let before = store.get_fuel().unwrap();
                run.call(&mut store, i).unwrap();
                println!("{f} {i:2} {:>11}", before - store.get_fuel().unwrap());
            }
        }
        return;
    }
    for f in ["run_a", "run_b"] {
        let mut store = Store::new(&engine, ());
        store.set_fuel(u64::MAX).unwrap();
        let inst = Instance::new(&mut store, &module, &[]).unwrap();
        let run = inst.get_typed_func::<(), u64>(&mut store, f).unwrap();
        let before = store.get_fuel().unwrap();
        let ck = run.call(&mut store, ()).unwrap();
        let used = before - store.get_fuel().unwrap();
        let calls = inst.get_typed_func::<(), u64>(&mut store, "calls").unwrap().call(&mut store, ()).unwrap();
        let m = inst.get_typed_func::<(), u64>(&mut store, "matches").unwrap().call(&mut store, ()).unwrap();
        println!("{f}  fuel {used:>12}  checksum {ck:016x} calls {calls} matches {m}");
    }
}
