



/// MTimer driver
pub struct MTimer<'d> {
    _phantom: PhantomData<&'d ()>,
    config: Config,
}

impl<'d> MTimer<'d> {
    pub fn new(
        _inner: Peri<'d, crate::peripherals::POWMAN>,
        _irq: impl interrupt::typelevel::Binding<interrupt::typelevel::POWMAN_IRQ_TIMER, InterruptHandler> + 'd,
        config: Config,
    ) -> Self {
        Self {
            _phantom: PhantomData,
            config,
        }

    /// Start the timer
    ///
    /// The timer will begin counting from its current value.
    pub fn start(&mut self) {
    }


        /// Stop the timer
    ///
    /// The timer will stop counting but retain its current value.
    pub fn stop(&mut self) {
 

    }


        /// Check if the timer is currently running
    pub fn is_running(&self) -> bool {


    }


        /// Read the current counter value in milliseconds
    ///
    /// This reads the 64-bit counter value with rollover protection.
    /// The value represents milliseconds since the counter was last set.
    pub fn now(&self) -> u64 {
 

    }


    /// Set the counter value in micro seconds
    ///
    /// This allows you to initialize the counter to any value (e.g., milliseconds since epoch,
    /// or 0 to start counting from boot).
    ///
    /// Note: Timer must be stopped before calling this function.
    pub fn set_counter(&mut self, value_ms: u64) {


    }

    /// Set an alarm for a specific counter value (in microseconds)
    ///
    /// The alarm will fire when the counter reaches this value.
    /// Returns an error if the alarm time is in the past.
    ///

    pub fn set_alarm(&mut self, alarm_ms: u64) -> Result<(), Error> {



    }

    /// Enable the alarm interrupt 
    ///
    fn enable_alarm_interrupt(&mut self) {


    }

    /// Disable the alarm interrupt (INTE.TIMER)
    pub fn disable_alarm_interrupt(&mut self) {


    }

    /// Set the internal alarm value in microseconds
    #[inline(always)]
    fn set_alarm_value(&mut self, alarm_ms: u64) {

    }    


    
    /// Check if the alarm has fired
    pub fn alarm_fired(&self) -> bool {


    }

    /// Clear the alarm flag
    pub fn clear_alarm(&mut self) {


    }


    /// Disable the alarm
    pub fn disable_alarm(&mut self) {


    }


    /// Enable the alarm
    pub fn enable_alarm(&mut self) {


    }

    

}


impl interrupt::typelevel::Handler<interrupt::typelevel::POWMAN_IRQ_TIMER> for InterruptHandler {
    #[inline(always)]
    unsafe fn on_interrupt() {


    }

}