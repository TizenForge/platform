//! Dedicated S90C process only. See docs/ui-toolkits.md for ABI assumptions.
use std::time::Duration;
use tizenforge_dali::s90c::{Actors, Route};
use tizenforge_dali::{Action, Event, Handler, Result, Window};

tizenforge_dali::app_main!(scene);

fn batch(mut read: impl FnMut() -> Result<u32>) -> Result<u128> {
    let start = std::time::Instant::now();
    for _ in 0..100_000 {
        std::hint::black_box(read()?);
    }
    Ok(start.elapsed().as_nanos())
}

fn scene(window: &Window) -> Result<Handler<'_>> {
    let path = window.data_dir().join("dali-abi.log");
    std::fs::write(&path, "init\n")?;
    let p = window.group()?;
    let t = window.label()?;
    let a = p.child_count()?;
    p.add(&t)?;
    let b = p.child_count()?;
    assert!(t.add(&p).is_err());
    t.unparent()?;
    let counts = [a, b, p.child_count()?];
    assert_eq!(counts, [0, 1, 0]);
    let mut report = String::new();
    for (i, route) in [Route::Direct, Route::Binder].into_iter().enumerate() {
        // SAFETY: dedicated S90C process with no managed runtime.
        let actors = unsafe { Actors::new(window, route) }?;
        let mut parent = actors.group()?;
        let mut child = actors.label()?;
        assert!(parent.is_valid()? && child.is_valid()?);
        let before = parent.child_count()?;
        // SAFETY: fresh unattached actors from the same route.
        unsafe { parent.add(&mut child) }?;
        let attached = parent.child_count()?;
        child.unparent()?;
        assert_eq!([before, attached, parent.child_count()?], counts);
        if route == Route::Binder {
            assert_eq!(parent.set_binder_name("Rust TV ✓")?, "Rust TV ✓");
        }
        let group = parent.retain()?;
        // Both handles refer to the same empty actor. Alternate which runs first.
        for round in 0..10 {
            let ordinary = || batch(|| group.child_count());
            let native = || batch(|| parent.child_count());
            let (a, n) = if round % 2 == 0 {
                (ordinary()?, native()?)
            } else {
                let n = native()?;
                (ordinary()?, n)
            };
            report.push_str(&format!("{route:?} {round} {a} {n}\n"));
        }
        let text = child.retain()?;
        drop(child);
        drop(parent);
        group.place(90., 100. + i as f32 * 110., 800., 110.)?;
        text.place(0., 0., 800., 100.)?;
        text.font(52., [255; 4])?;
        text.text(&format!("Rust via {route:?}"))?;
        group.add(&text)?;
        window.attach(&group)?;
    }
    window.interval(Some(Duration::from_millis(400)))?;
    Ok(Box::new(move |event| {
        if event == Event::Tick {
            std::fs::write(&path, format!("{report}ordinary, direct, binder: {counts:?}\nUTF-8 ok\nresult=0\n"))?;
            return Ok(Action::Quit);
        }
        Ok(Action::Continue)
    }))
}
