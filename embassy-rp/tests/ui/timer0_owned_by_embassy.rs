use embassy_rp::peripherals::TIMER0;
use embassy_rp::std_timer::StdTimer;

fn main() {
    let _: fn(StdTimer<'static, TIMER0>) = |_| {};
}
