use crate::AppControl;
use crate::Result;
use crate::app_control::NativeAppControl as Control;
use crate::message;
use crate::sys::{Call, Code};
use libc::{time_t, tm};
use std::ffi::{c_int, c_void};
use std::ops::BitOr;
use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tizenforge_sys::capi_appfw_alarm as sys;
use tizenforge_sys::capi_appfw_app_control::app_control_h;

fn date(time: SystemTime) -> Result<tm> {
    let seconds = time.duration_since(UNIX_EPOCH).ok().and_then(|time| time_t::try_from(time.as_secs()).ok());
    // SAFETY: tm has only integers and a pointer, so all zero bytes are a valid value.
    let mut date: tm = unsafe { std::mem::zeroed() };
    match seconds {
        // SAFETY: both pointers come from references, and localtime_r is thread-safe.
        Some(seconds) if !unsafe { libc::localtime_r(&seconds, &mut date) }.is_null() => Ok(date),
        _ => Err(message(crate::ErrorKind::InvalidParameter, format!("the TV has no date for {time:?}"))),
    }
}

fn time(mut date: tm) -> Result<SystemTime> {
    date.tm_isdst = -1;
    // SAFETY: the pointer comes from a reference, and mktime only reads and normalizes the date.
    let seconds = unsafe { libc::mktime(&mut date) };
    let seconds = u64::try_from(seconds).map_err(|_| message(crate::ErrorKind::Other, format!("a wrong date: {seconds}")))?;
    Ok(UNIX_EPOCH + Duration::from_secs(seconds))
}

fn seconds(duration: Duration) -> Result<c_int> {
    c_int::try_from(duration.as_secs())
        .map_err(|_| message(crate::ErrorKind::InvalidParameter, format!("{duration:?} is too long for an alarm")))
}

/// One or more days of the week, as `Tizen.Applications.AlarmWeekFlag`. `|` joins them. `WEEK_DAYS` is Monday to Friday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AlarmWeekFlag(c_int);

impl AlarmWeekFlag {
    pub const SUNDAY: AlarmWeekFlag = AlarmWeekFlag(0x01);
    pub const MONDAY: AlarmWeekFlag = AlarmWeekFlag(0x02);
    pub const TUESDAY: AlarmWeekFlag = AlarmWeekFlag(0x04);
    pub const WEDNESDAY: AlarmWeekFlag = AlarmWeekFlag(0x08);
    pub const THURSDAY: AlarmWeekFlag = AlarmWeekFlag(0x10);
    pub const FRIDAY: AlarmWeekFlag = AlarmWeekFlag(0x20);
    pub const SATURDAY: AlarmWeekFlag = AlarmWeekFlag(0x40);
    pub const ALL_DAYS: AlarmWeekFlag = AlarmWeekFlag(0x7f);
    pub const WEEK_DAYS: AlarmWeekFlag = AlarmWeekFlag(0x3e);

    pub fn contains(self, days: AlarmWeekFlag) -> bool {
        self.0 & days.0 == days.0
    }
}

impl BitOr for AlarmWeekFlag {
    type Output = AlarmWeekFlag;

    fn bitor(self, other: AlarmWeekFlag) -> AlarmWeekFlag {
        AlarmWeekFlag(self.0 | other.0)
    }
}

/// A launch request that the TV sends at a later time, as `Tizen.Applications.Alarm`. The TV keeps it after the end of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Alarm(c_int);

impl Alarm {
    /// The launch request of the alarm has this number as the text `http://tizen.org/appcontrol/data/alarm_id` in its extra data.
    pub fn alarm_id(&self) -> i32 {
        self.0
    }

    /// The next time of the alarm.
    pub fn scheduled_date(&self) -> Result<SystemTime> {
        // SAFETY: tm has only integers and a pointer, so all zero bytes are a valid value.
        let mut date: tm = unsafe { std::mem::zeroed() };
        // SAFETY: the date is valid for the write.
        unsafe { sys::alarm_get_scheduled_date(self.0, &mut date) }?.code()?;
        time(date)
    }

    pub fn set_scheduled_date(&self, time: SystemTime) -> Result<()> {
        let mut date = date(time)?;
        // SAFETY: the date is valid during the call, and the library only reads it.
        unsafe { sys::alarm_update_date(self.0, &mut date) }?.code()
    }

    /// Gives zero for an alarm without a period.
    pub fn period(&self) -> Result<Duration> {
        let mut period = 0;
        // SAFETY: the period is valid for the write.
        unsafe { sys::alarm_get_scheduled_period(self.0, &mut period) }?.code()?;
        Ok(Duration::from_secs(period.max(0) as u64))
    }

    pub fn set_period(&self, period: Duration) -> Result<()> {
        let period = seconds(period)?;
        // SAFETY: the call takes only integers.
        unsafe { sys::alarm_update_period(self.0, period) }?.code()
    }

    /// Gives an error for an alarm without days.
    pub fn week_flag(&self) -> Result<AlarmWeekFlag> {
        let mut days = 0;
        // SAFETY: the days are valid for the write.
        unsafe { sys::alarm_get_scheduled_recurrence_week_flag(self.0, &mut days) }?.code()?;
        Ok(AlarmWeekFlag(days))
    }

    pub fn set_week_flag(&self, days: AlarmWeekFlag) -> Result<()> {
        // SAFETY: the call takes only integers.
        unsafe { sys::alarm_update_week_flag(self.0, days.0) }?.code()
    }

    pub fn app_control(&self) -> Result<AppControl> {
        let mut handle = ptr::null_mut();
        // SAFETY: the handle is valid for the write.
        unsafe { sys::alarm_get_app_control(self.0, &mut handle) }?.code()?;
        // SAFETY: on success the library gives a new app control that the caller must destroy, and Control takes it.
        unsafe { Control::from_handle(handle) }.read()
    }

    pub fn cancel(&self) -> Result<()> {
        // SAFETY: the call takes only integers.
        unsafe { sys::alarm_cancel(self.0) }?.code()
    }
}

/// Makes alarms, as `Tizen.Applications.AlarmManager`. An alarm starts an app with a UI. The TV refuses an alarm for a service app.
/// Needs the privileges `alarm.get`, `alarm.set` and `appmanager.launch`.
pub struct AlarmManager;

impl AlarmManager {
    fn create(request: &AppControl, schedule: impl FnOnce(app_control_h, &mut c_int) -> Call<c_int>) -> Result<Alarm> {
        let control = Control::new(request)?;
        let mut id = 0;
        schedule(control.handle(), &mut id)?.code()?;
        Ok(Alarm(id))
    }

    /// Sends the request one time after the delay. The TV counts whole seconds.
    pub fn create_alarm_after(delay: Duration, request: &AppControl) -> Result<Alarm> {
        let delay = seconds(delay)?;
        // SAFETY: the app control lives until create returns, and the ID is valid for the write.
        Self::create(request, |handle, id| unsafe { sys::alarm_schedule_once_after_delay(handle, delay, id) })
    }

    /// Sends the request after the delay, and then one time in each period. The TV moves the time to send more alarms together.
    /// The first request can thus come almost one period late. `Alarm::scheduled_date` gives the time.
    pub fn create_periodic_alarm(delay: Duration, period: Duration, request: &AppControl) -> Result<Alarm> {
        let (delay, period) = (seconds(delay)?, seconds(period)?);
        // SAFETY: the app control lives until create returns, and the ID is valid for the write.
        Self::create(request, |handle, id| unsafe { sys::alarm_schedule_after_delay(handle, delay, period, id) })
    }

    /// Sends the request one time at this time.
    pub fn create_alarm_at(time: SystemTime, request: &AppControl) -> Result<Alarm> {
        let mut date = date(time)?;
        // SAFETY: the app control and the date live during the call, and the ID is valid for the write.
        Self::create(request, |handle, id| unsafe { sys::alarm_schedule_once_at_date(handle, &mut date, id) })
    }

    /// Sends the request from this time on, at the same time of each of the days.
    pub fn create_weekly_alarm(time: SystemTime, days: AlarmWeekFlag, request: &AppControl) -> Result<Alarm> {
        let mut date = date(time)?;
        // SAFETY: the app control and the date live during the call, and the ID is valid for the write.
        Self::create(request, |handle, id| unsafe { sys::alarm_schedule_with_recurrence_week_flag(handle, &mut date, days.0, id) })
    }

    pub fn cancel_all() -> Result<()> {
        // SAFETY: the call takes no arguments.
        unsafe { sys::alarm_cancel_all() }?.code()
    }

    pub fn scheduled_alarms() -> Result<Vec<Alarm>> {
        /// # Safety
        ///
        /// `data` must point to a `Vec<Alarm>` that no other reference uses during the call.
        unsafe extern "C" fn visit(id: c_int, data: *mut c_void) -> bool {
            // SAFETY: the data is the vector of scheduled_alarms, which lives during the foreach.
            unsafe { &mut *data.cast::<Vec<Alarm>>() }.push(Alarm(id));
            true
        }
        let mut alarms = Vec::<Alarm>::new();
        // SAFETY: the vector lives until the foreach returns, and the library calls visit only during the foreach.
        unsafe { sys::alarm_foreach_registered_alarm(Some(visit), (&mut alarms as *mut Vec<Alarm>).cast()) }?.code()?;
        Ok(alarms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_gives_its_time_again() {
        for seconds in [0, 951_782_400, 1_783_000_001, 2_000_000_000] {
            let time = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(super::time(date(time).unwrap()).unwrap(), time);
        }
        let part = Duration::from_millis(1_783_000_001_900);
        assert_eq!(super::time(date(UNIX_EPOCH + part).unwrap()).unwrap(), UNIX_EPOCH + Duration::from_secs(part.as_secs()));
        assert!(date(UNIX_EPOCH - Duration::from_secs(1)).is_err());
    }

    #[test]
    fn a_date_has_the_fields_of_the_library() {
        let date = date(UNIX_EPOCH + Duration::from_secs(951_739_200)).unwrap();
        let (day, week_day, year_day) = (date.tm_mday, date.tm_wday, date.tm_yday);
        assert_eq!((date.tm_year, date.tm_mon), (100, 1));
        assert!((28..=29).contains(&day) && week_day == (day + 1) % 7 && year_day == day + 30, "{day} {week_day} {year_day}");
    }

    #[test]
    fn the_days_join() {
        use AlarmWeekFlag as Day;
        let days = [Day::MONDAY, Day::TUESDAY, Day::WEDNESDAY, Day::THURSDAY, Day::FRIDAY].into_iter().reduce(|a, b| a | b).unwrap();
        assert_eq!(days, Day::WEEK_DAYS);
        assert_eq!(days | Day::SATURDAY | Day::SUNDAY, Day::ALL_DAYS);
        assert!(days.contains(Day::MONDAY | Day::FRIDAY) && !days.contains(Day::MONDAY | Day::SUNDAY));
    }

    #[test]
    fn a_delay_must_fit() {
        assert_eq!(seconds(Duration::from_millis(5900)).unwrap(), 5);
        assert!(seconds(Duration::from_secs(1 << 31)).is_err());
    }
}
