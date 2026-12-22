//! The headless menu on the PC, against the fake service. `fake/run` starts it. The arguments are keys, or `walk`. Without
//! arguments it reads the keys from the input.

#[path = "../src/menu.rs"]
mod menu;

use std::io::BufRead;
use tizenforge_system::bus::Bus;

fn main() -> tizenforge_app::Result<()> {
    let _bus = Bus::system()?;
    let mut menu = menu::Menu::open()?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments == ["walk"] {
        let count = menu.walk(&mut |text| println!("{text}"))?;
        println!("{count} items");
        return Ok(());
    }
    print!("{}", menu.text());
    let mut press = |line: &str| {
        for key in line.split_whitespace() {
            match menu.press(key) {
                Ok(message) => message.iter().for_each(|text| println!("{text}")),
                Err(e) => println!("error: {e}"),
            }
        }
        print!("{}", menu.text());
    };
    if arguments.is_empty() {
        std::io::stdin().lock().lines().map_while(std::io::Result::ok).for_each(|line| press(&line));
    } else {
        press(&arguments.join(" "));
    }
    Ok(())
}
