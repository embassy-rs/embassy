use embassy_rp::peripherals::TIMER1;
use embassy_rp::std_timer::StdTimer;

fn main() {
    let _: fn(StdTimer<'static, TIMER1>) = |_| {};
}
