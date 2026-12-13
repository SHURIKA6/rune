//! Host-signal fire fast path: Script::fire must skip argument conversion
//! (no VM entry) when a signal is unknown or has no listeners, and must
//! deliver normally to connected, once, and waiting listeners.

use crate::{Data, Script, ScriptOptions, Sources};

fn signal_script(name: &str) -> Script {
    let options = ScriptOptions::new().setup(|host| {
        let signal = host.signal("changed")?;
        let ctx = host.ctx();
        let module = ctx.new_object(1);
        ctx.obj_set_str(module, "changed", signal);
        host.register_module("@app/host", module);
        Ok(())
    });
    let src = r#"
const host = require("@app/host");
const seen = {};
let conn = null;
let handle = null;
module.exports = {
    connect() { conn = host.changed.Connect((v) => { seen.signal = v; }); },
    once() { host.changed.Once((v) => { seen.once = v; }); },
    disconnect() { if (conn) conn.Disconnect(); },
    startWait() { host.changed.Wait().then((v) => { seen.waited = v; }); },
    startWaitTask() {
        handle = task.spawn(async () => {
            await host.changed.Wait();
            seen.waitedTask = true;
        });
    },
    stopWaitTask() { task.cancel(handle); },
    tick() {},
    seen() { return seen; },
};
"#;
    let script = Script::with_options(name, Sources::single(src), options);
    assert!(script.error().is_none(), "start: {:?}", script.error());
    script
}

fn call(script: &Script, name: &str) {
    // A tick entry drains spawned listener tasks and promise microtasks.
    script.call(name, []).expect("export call");
}

fn seen(script: &Script) -> Data {
    script.query("seen", []).expect("seen query")
}

#[test]
fn fire_unknown_or_quiet_signal_skips_vm_entry() {
    let script = signal_script("fire_quiet");
    let before = script.metrics().vm_calls;

    assert!(!script.fire("missing", [Data::Bytes(vec![7u8; 4096])]));
    assert!(!script.fire("changed", [Data::Bytes(vec![7u8; 4096])]));
    assert_eq!(
        script.metrics().vm_calls,
        before,
        "quiet fires must not enter the VM (no conversion, no settle)"
    );

    call(&script, "connect");
    assert!(script.fire("changed", [Data::from("hello")]));
    call(&script, "tick");
    assert_eq!(seen(&script).get("signal").as_str(), Some("hello"));

    // Disconnect is idempotent in the prelude; the second call must not
    // resurrect or corrupt listener state.
    call(&script, "disconnect");
    call(&script, "disconnect");
    let before = script.metrics().vm_calls;
    assert!(!script.fire("changed", [Data::from("hello")]));
    assert_eq!(
        script.metrics().vm_calls,
        before,
        "fire after disconnect must skip the VM"
    );
}

#[test]
fn fire_delivers_to_once_and_pending_wait_then_goes_quiet() {
    let script = signal_script("fire_once_wait");

    call(&script, "once");
    assert!(script.fire("changed", [Data::from("first")]));
    call(&script, "tick");
    assert_eq!(seen(&script).get("once").as_str(), Some("first"));
    let before = script.metrics().vm_calls;
    assert!(!script.fire("changed", [Data::from("second")]));
    assert_eq!(
        script.metrics().vm_calls,
        before,
        "consumed Once must go quiet"
    );

    call(&script, "startWait");
    assert!(script.fire("changed", [Data::from("woke")]));
    call(&script, "tick");
    assert_eq!(seen(&script).get("waited").as_str(), Some("woke"));
    let before = script.metrics().vm_calls;
    assert!(!script.fire("changed", [Data::from("again")]));
    assert_eq!(
        script.metrics().vm_calls,
        before,
        "settled Wait must go quiet"
    );
}

#[test]
fn fire_after_wait_task_cancelled_returns_false() {
    let script = signal_script("fire_wait_cancelled");

    call(&script, "startWaitTask");
    call(&script, "tick");
    call(&script, "stopWaitTask");
    call(&script, "tick");
    let before = script.metrics().vm_calls;
    assert!(!script.fire("changed", [Data::from("ping")]));
    assert_eq!(
        script.metrics().vm_calls,
        before,
        "cancelled Wait must go quiet through the Rust fire probe"
    );
    call(&script, "tick");
    assert_ne!(
        seen(&script).get("waitedTask").as_bool(),
        Some(true),
        "cancelled waiter must not resume"
    );
}
