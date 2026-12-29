use embassy_rp::peripherals::TIMER0;
use embassy_rp::std_timer::{Instance, StdTimer};

fn require_std_timer_instance<T: Instance>() {}

fn main() {
    require_std_timer_instance::<TIMER0>();

    let _: fn(StdTimer<'static, TIMER0>) = |_| {};
}
