//! Pretends to be the controlling machine: moves the cursor to the middle of the screen,
//! draws a circle and clicks, or turns the wheel. Lets the Mac side be tested without a Windows PC.

use std::f64::consts::TAU;
use std::net::IpAddr;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use nb_net::{UdpSender, DEFAULT_PORT};
use nb_protocol::{Button, Msg};

const USAGE: &str = "\
Usage: fake-sender [--clicks <n>] [--drag] [--scroll <notches>] [--peer <ip>] [--port <n>]
  --clicks <n>  clicks at the end: 1 (default), 2 = double-click, 3 = triple-click
  --drag        hold the left button while drawing the circle
  --scroll <n>  only turn the wheel n notches (negative = towards you) and back, first
                in whole notches, then in quarters like a high-resolution wheel";

const RADIUS: f64 = 150.0;
const STEPS: u32 = 750;
const STEP: Duration = Duration::from_millis(4);
const MIDDLE: i32 = 32768;

fn main() -> Result<()> {
    let (mut clicks, mut drag, mut scroll) = (1u32, false, None);
    let (mut peer, mut port) = (IpAddr::from([127, 0, 0, 1]), DEFAULT_PORT);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--clicks" => clicks = value()?.parse()?,
            "--drag" => drag = true,
            "--scroll" => scroll = Some(value()?.parse::<i16>()?),
            "--peer" => peer = value()?.parse()?,
            "--port" => port = value()?.parse()?,
            _ => bail!("{USAGE}"),
        }
    }

    let mut net = UdpSender::connect((peer, port).into())?;
    net.send(&Msg::Ping { t: 0 })?;
    if net.replies(Duration::from_secs(1))?.recv().is_none() {
        bail!("no answer from {peer}:{port}. Is `nexora-bridge-daemon --listen` running?");
    }
    for n in (1..=3).rev() {
        println!("starting in {n}... (hands off the mouse)");
        net.send(&Msg::Ping { t: 0 })?; // keeps the connection alive
        sleep(Duration::from_secs(1));
    }

    net.send(&Msg::Enter {
        x: MIDDLE,
        y: MIDDLE,
        mods: 0,
        seq: 1,
    })?;
    if let Some(notches) = scroll {
        turn_wheel(&mut net, notches)?;
        net.send(&Msg::Leave { seq: 1 })?;
        println!("done: {notches} notch(es) and back, twice");
        return Ok(());
    }
    if drag {
        button(&mut net, true)?;
    }
    circle(&mut net)?;
    if drag {
        button(&mut net, false)?;
    }
    sleep(Duration::from_millis(600)); // so that the clicks do not join the drag
    for _ in 0..clicks {
        button(&mut net, true)?;
        sleep(Duration::from_millis(40));
        button(&mut net, false)?;
        sleep(Duration::from_millis(80));
    }
    net.send(&Msg::Leave { seq: 1 })?;
    println!("done: 1 circle, {clicks} click(s)");
    Ok(())
}

/// Starts and ends at the same point: each delta is the difference of two rounded
/// positions, so rounding errors do not add up.
fn circle(net: &mut UdpSender) -> Result<()> {
    let at = |step: u32| {
        let angle = TAU * f64::from(step) / f64::from(STEPS);
        (
            (RADIUS * angle.cos()).round() as i16,
            (RADIUS * angle.sin()).round() as i16,
        )
    };
    let start = Instant::now();
    let mut last = at(0);
    for step in 1..=STEPS {
        let (x, y) = at(step);
        net.send(&Msg::Motion {
            seq: step as u16,
            dx: x - last.0,
            dy: y - last.1,
        })?;
        last = (x, y);
        sleep((STEP * step).saturating_sub(start.elapsed()));
    }
    Ok(())
}

/// `notches` there and back, in whole notches and then in quarters.
fn turn_wheel(net: &mut UdpSender, notches: i16) -> Result<()> {
    let mut seq = 0;
    for parts in [1, 4] {
        for direction in [1, -1] {
            for _ in 0..u32::from(notches.unsigned_abs()) * parts {
                seq += 1;
                let dy = notches.signum() * direction * (120 / parts as i16);
                net.send(&Msg::Scroll { seq, dx: 0, dy })?;
                sleep(Duration::from_millis(120 / u64::from(parts)));
            }
            sleep(Duration::from_millis(700));
        }
    }
    Ok(())
}

fn button(net: &mut UdpSender, down: bool) -> Result<()> {
    let btn = Button::Left;
    net.send(&Msg::Button { btn, down })?;
    Ok(())
}
