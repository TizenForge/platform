use std::time::Duration;
use tizenforge_dali::{Action, Event, Handler, Result, Window};

tizenforge_dali::app_main!(scene);

fn scene(window: &Window) -> Result<Handler<'_>> {
    let log = window.data_dir().join("dali-scene.log");
    std::fs::write(&log, "init\n")?;
    window.background([16, 24, 32, 255])?;
    let group = window.group()?;
    group.place(100., 300., 1200., 300.)?;
    window.attach(&group)?;
    let card = window.control()?;
    card.fill([30, 96, 164, 255], 18.)?;
    card.place(0., 0., 600., 160.)?;
    group.add(&card)?;
    let label = window.label()?;
    label.text("Rust on DALi")?;
    label.font(56., [255; 4])?;
    label.place(40., 24., 520., 100.)?;
    card.add(&label)?;
    let image = window.image()?;
    image.visible(false)?;
    group.add(&image)?;
    image.unparent()?;
    assert_eq!(group.child_count()?, 1);
    let motion = window.animation(Duration::from_millis(250))?;
    motion.to(&card, 200., 0., 660., 176.)?;
    motion.play()?;
    window.interval(Some(Duration::from_millis(700)))?;
    let mut ticks = 0;
    let mut right = false;
    Ok(Box::new(move |event| {
        match event {
            Event::Tick => {
                ticks += 1;
                if (right && ticks >= 2) || ticks >= 25 {
                    motion.stop()?;
                    label.unparent()?;
                    assert_eq!(card.child_count()?, 0);
                    std::fs::write(&log, if right { "key=Right\nok\n" } else { "timeout\n" })?;
                    return Ok(Action::Quit);
                }
                label.text("Tick")?;
            }
            Event::Key(key) => {
                right |= key == "Right";
                label.text(key)?;
                std::fs::write(&log, format!("key={key}\n"))?;
            }
            _ => {}
        }
        Ok(Action::Continue)
    }))
}
