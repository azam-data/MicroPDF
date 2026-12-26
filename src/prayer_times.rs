//! Pure-Rust offline 5-time Salah + Sunrise/Sunset astronomical calculator
//! with Mazhab (Shafi vs Hanafi) and Country/City preset database.

use crate::vault::{CalcMethod, DstMode, Mazhab, PrayerConfig};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PrayerTimes {
    /// Minutes from midnight (0..1440)
    pub fajr: i32,
    pub sunrise: i32,
    pub dhuhr: i32,
    pub asr: i32,
    pub sunset: i32,
    pub maghrib: i32,
    pub isha: i32,
}

#[derive(Copy, Clone, Debug)]
pub struct CityPreset {
    pub country: &'static str,
    pub city: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub tz_offset_min: i32,
    pub default_method: CalcMethod,
}

pub const CITY_PRESETS: &[CityPreset] = &[
    CityPreset { country: "Bangladesh", city: "Dhaka", lat: 23.8103, lon: 90.4125, tz_offset_min: 360, default_method: CalcMethod::Karachi },
    CityPreset { country: "Bangladesh", city: "Chattogram", lat: 22.3569, lon: 91.7832, tz_offset_min: 360, default_method: CalcMethod::Karachi },
    CityPreset { country: "Bangladesh", city: "Sylhet", lat: 24.8949, lon: 91.8687, tz_offset_min: 360, default_method: CalcMethod::Karachi },
    CityPreset { country: "Bangladesh", city: "Rajshahi", lat: 24.3745, lon: 88.6042, tz_offset_min: 360, default_method: CalcMethod::Karachi },
    CityPreset { country: "Bangladesh", city: "Khulna", lat: 22.8456, lon: 89.5403, tz_offset_min: 360, default_method: CalcMethod::Karachi },
    CityPreset { country: "Saudi Arabia", city: "Makkah", lat: 21.3891, lon: 39.8579, tz_offset_min: 180, default_method: CalcMethod::UmmAlQura },
    CityPreset { country: "Saudi Arabia", city: "Madinah", lat: 24.5247, lon: 39.5692, tz_offset_min: 180, default_method: CalcMethod::UmmAlQura },
    CityPreset { country: "Saudi Arabia", city: "Riyadh", lat: 24.7136, lon: 46.6753, tz_offset_min: 180, default_method: CalcMethod::UmmAlQura },
    CityPreset { country: "UAE", city: "Dubai", lat: 25.2048, lon: 55.2708, tz_offset_min: 240, default_method: CalcMethod::UmmAlQura },
    CityPreset { country: "UAE", city: "Abu Dhabi", lat: 24.4539, lon: 54.3773, tz_offset_min: 240, default_method: CalcMethod::UmmAlQura },
    CityPreset { country: "Pakistan", city: "Karachi", lat: 24.8607, lon: 67.0011, tz_offset_min: 300, default_method: CalcMethod::Karachi },
    CityPreset { country: "Pakistan", city: "Lahore", lat: 31.5204, lon: 74.3587, tz_offset_min: 300, default_method: CalcMethod::Karachi },
    CityPreset { country: "Pakistan", city: "Islamabad", lat: 33.6844, lon: 73.0479, tz_offset_min: 300, default_method: CalcMethod::Karachi },
    CityPreset { country: "India", city: "New Delhi", lat: 28.6139, lon: 77.2090, tz_offset_min: 330, default_method: CalcMethod::Karachi },
    CityPreset { country: "India", city: "Kolkata", lat: 22.5726, lon: 88.3639, tz_offset_min: 330, default_method: CalcMethod::Karachi },
    CityPreset { country: "India", city: "Mumbai", lat: 19.0760, lon: 72.8777, tz_offset_min: 330, default_method: CalcMethod::Karachi },
    CityPreset { country: "India", city: "Hyderabad", lat: 17.3850, lon: 78.4867, tz_offset_min: 330, default_method: CalcMethod::Karachi },
    CityPreset { country: "Malaysia", city: "Kuala Lumpur", lat: 3.1390, lon: 101.6869, tz_offset_min: 480, default_method: CalcMethod::Mwl },
    CityPreset { country: "Indonesia", city: "Jakarta", lat: -6.2088, lon: 106.8456, tz_offset_min: 420, default_method: CalcMethod::Mwl },
    CityPreset { country: "Singapore", city: "Singapore", lat: 1.3521, lon: 103.8198, tz_offset_min: 480, default_method: CalcMethod::Mwl },
    CityPreset { country: "Turkey", city: "Istanbul", lat: 41.0082, lon: 28.9784, tz_offset_min: 180, default_method: CalcMethod::Mwl },
    CityPreset { country: "Egypt", city: "Cairo", lat: 30.0444, lon: 31.2357, tz_offset_min: 120, default_method: CalcMethod::Egyptian },
    CityPreset { country: "United Kingdom", city: "London", lat: 51.5072, lon: -0.1276, tz_offset_min: 0, default_method: CalcMethod::Mwl },
    CityPreset { country: "United Kingdom", city: "Birmingham", lat: 52.4862, lon: -1.8904, tz_offset_min: 0, default_method: CalcMethod::Mwl },
    CityPreset { country: "United Kingdom", city: "Manchester", lat: 53.4808, lon: -2.2426, tz_offset_min: 0, default_method: CalcMethod::Mwl },
    CityPreset { country: "United States", city: "New York", lat: 40.7128, lon: -74.0060, tz_offset_min: -300, default_method: CalcMethod::Isna },
    CityPreset { country: "United States", city: "Chicago", lat: 41.8781, lon: -87.6298, tz_offset_min: -360, default_method: CalcMethod::Isna },
    CityPreset { country: "United States", city: "Los Angeles", lat: 34.0522, lon: -118.2437, tz_offset_min: -480, default_method: CalcMethod::Isna },
    CityPreset { country: "United States", city: "Houston", lat: 29.7604, lon: -95.3698, tz_offset_min: -360, default_method: CalcMethod::Isna },
    CityPreset { country: "Canada", city: "Toronto", lat: 43.6532, lon: -79.3832, tz_offset_min: -300, default_method: CalcMethod::Isna },
    CityPreset { country: "Canada", city: "Vancouver", lat: 49.2827, lon: -123.1207, tz_offset_min: -480, default_method: CalcMethod::Isna },
    CityPreset { country: "Germany", city: "Berlin", lat: 52.5200, lon: 13.4050, tz_offset_min: 60, default_method: CalcMethod::Mwl },
    CityPreset { country: "France", city: "Paris", lat: 48.8566, lon: 2.3522, tz_offset_min: 60, default_method: CalcMethod::Mwl },
    CityPreset { country: "Australia", city: "Sydney", lat: -33.8688, lon: 151.2093, tz_offset_min: 600, default_method: CalcMethod::Mwl },
    CityPreset { country: "Australia", city: "Melbourne", lat: -37.8136, lon: 144.9631, tz_offset_min: 600, default_method: CalcMethod::Mwl },
    CityPreset { country: "Japan", city: "Tokyo", lat: 35.6762, lon: 139.6503, tz_offset_min: 540, default_method: CalcMethod::Mwl },
];

pub fn unique_countries() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for p in CITY_PRESETS {
        if !out.contains(&p.country) {
            out.push(p.country);
        }
    }
    out
}

pub fn cities_for_country(country: &str) -> Vec<&'static CityPreset> {
    CITY_PRESETS
        .iter()
        .filter(|p| p.country.eq_ignore_ascii_case(country))
        .collect()
}

pub fn format_hhmm(mins: i32) -> String {
    let m = mins.rem_euclid(1440);
    format!("{:02}:{:02}", m / 60, m % 60)
}

pub fn format_tz_offset(tz_offset_min: i32) -> String {
    let sign = if tz_offset_min >= 0 { "+" } else { "-" };
    let abs = tz_offset_min.abs();
    let h = abs / 60;
    let m = abs % 60;
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

/// Converts a Unix timestamp (seconds) adjusted by `tz_offset_min` to `(year, month, day, hour, minute)`.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn unix_to_civil(unix_secs: i64, tz_offset_min: i32) -> (i32, u8, u8, u8, u8) {
    let local_secs = unix_secs + (tz_offset_min as i64) * 60;
    let days = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let hour = (rem / 3600) as u8;
    let min = ((rem % 3600) / 60) as u8;

    // Howard Hinnant's civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m, d, hour, min)
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn now_civil_hms(tz_offset_min: i32) -> (i32, u8, u8, u8, u8, u8) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d, h, min) = unix_to_civil(secs, tz_offset_min);
    let sec = ((secs + (tz_offset_min as i64) * 60).rem_euclid(60)) as u8;
    (y, m, d, h, min, sec)
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Copy, Clone)]
struct SystemTimeWin {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

#[cfg(unix)]
/// Properly aligned POSIX + BSD/glibc `struct tm` layout for `localtime_r` (R2).
#[repr(C)]
struct LibcTm {
    tm_sec: std::ffi::c_int,
    tm_min: std::ffi::c_int,
    tm_hour: std::ffi::c_int,
    tm_mday: std::ffi::c_int,
    tm_mon: std::ffi::c_int,
    tm_year: std::ffi::c_int,
    tm_wday: std::ffi::c_int,
    tm_yday: std::ffi::c_int,
    tm_isdst: std::ffi::c_int,
    tm_gmtoff: std::ffi::c_long,
    tm_zone: *const std::ffi::c_char,
}

#[cfg(unix)]
fn local_now_tm() -> Option<LibcTm> {
    unsafe extern "C" {
        fn localtime_r(timep: *const std::ffi::c_long, result: *mut LibcTm) -> *mut LibcTm;
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as std::ffi::c_long)
        .unwrap_or(0);
    let mut tm = LibcTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    let ptr = unsafe { localtime_r(&secs, &mut tm) };
    if ptr.is_null() { None } else { Some(tm) }
}

/// Returns the OS system local wall-clock `(year, month, day, hour, minute, second)`,
/// automatically respecting the operating system's timezone and Daylight Saving Time (N12).
pub fn local_now_civil_hms() -> (i32, u8, u8, u8, u8, u8) {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin {
            w_year: 1970,
            w_month: 1,
            w_day_of_week: 0,
            w_day: 1,
            w_hour: 0,
            w_minute: 0,
            w_second: 0,
            w_milliseconds: 0,
        };
        unsafe {
            GetLocalTime(&mut st);
        }
        return (
            st.w_year as i32,
            (st.w_month as u8).clamp(1, 12),
            (st.w_day as u8).clamp(1, 31),
            (st.w_hour as u8).min(23),
            (st.w_minute as u8).min(59),
            (st.w_second as u8).min(59),
        );
    }

    #[cfg(unix)]
    {
        if let Some(tm) = local_now_tm() {
            return (
                tm.tm_year + 1900,
                (tm.tm_mon + 1).clamp(1, 12) as u8,
                tm.tm_mday.clamp(1, 31) as u8,
                tm.tm_hour.clamp(0, 23) as u8,
                tm.tm_min.clamp(0, 59) as u8,
                tm.tm_sec.clamp(0, 59) as u8,
            );
        }
        return now_civil_hms(0);
    }

    #[cfg(not(any(target_os = "windows", unix)))]
    {
        now_civil_hms(0)
    }
}

/// Returns the operating system's current UTC offset in minutes (including DST if active),
/// e.g. `+60` for UK BST, `-240` for US EDT, `+360` for Bangladesh Standard Time (R3).
pub fn local_utc_offset_minutes() -> Option<i32> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct TimeZoneInformation {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: SystemTimeWin,
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: SystemTimeWin,
            daylight_bias: i32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetTimeZoneInformation(lp_tz_info: *mut TimeZoneInformation) -> u32;
        }
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        const TIME_ZONE_ID_INVALID: u32 = 0xFFFF_FFFF;
        let zero_st = SystemTimeWin {
            w_year: 0,
            w_month: 0,
            w_day_of_week: 0,
            w_day: 0,
            w_hour: 0,
            w_minute: 0,
            w_second: 0,
            w_milliseconds: 0,
        };
        let mut tzi = TimeZoneInformation {
            bias: 0,
            standard_name: [0; 32],
            standard_date: zero_st,
            standard_bias: 0,
            daylight_name: [0; 32],
            daylight_date: zero_st,
            daylight_bias: 0,
        };
        let ret = unsafe { GetTimeZoneInformation(&mut tzi) };
        return match ret {
            TIME_ZONE_ID_INVALID => None,
            TIME_ZONE_ID_DAYLIGHT => Some(-(tzi.bias + tzi.daylight_bias)),
            TIME_ZONE_ID_STANDARD => Some(-(tzi.bias + tzi.standard_bias)),
            _ => Some(-tzi.bias),
        };
    }

    #[cfg(unix)]
    {
        let tm = local_now_tm()?;
        Some((tm.tm_gmtoff / 60) as i32)
    }

    #[cfg(not(any(target_os = "windows", unix)))]
    {
        None
    }
}

/// Pure helper resolving whether +60 min DST should be applied for a city with standard offset
/// `base_tz_min`. In `DstMode::Auto`, applies +60 only when `os_utc_offset_min == Some(base_tz_min + 60)`,
/// so viewing a city in a different time zone never inherits the local machine's DST (R3).
pub fn resolve_dst_active_with_os_offset(
    base_tz_min: i32,
    dst_mode: DstMode,
    os_utc_offset_min: Option<i32>,
) -> bool {
    match dst_mode {
        DstMode::On => true,
        DstMode::Off => false,
        DstMode::Auto => os_utc_offset_min == Some(base_tz_min + 60),
    }
}

/// Returns whether +60 min DST is currently active for `base_tz_min` under `dst_mode` (R3).
pub fn effective_dst_active(base_tz_min: i32, dst_mode: DstMode) -> bool {
    resolve_dst_active_with_os_offset(base_tz_min, dst_mode, local_utc_offset_minutes())
}

pub fn local_now_civil() -> (i32, u8, u8, u8, u8) {
    let (y, m, d, h, min, _) = local_now_civil_hms();
    (y, m, d, h, min)
}

/// Returns `0 = Sunday .. 6 = Saturday` using Sakamoto's algorithm.
pub fn weekday_from_ymd(year: i32, month: u8, day: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year;
    let m = month.clamp(1, 12) as usize;
    if m < 3 {
        y -= 1;
    }
    ((y + y / 4 - y / 100 + y / 400 + T[m - 1] + day as i32).rem_euclid(7)) as u8
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Computes Qibla bearing in degrees `(0..360)` and cardinal direction towards the Kaaba.
pub fn qibla_bearing(lat_deg: f64, lon_deg: f64) -> (u16, &'static str) {
    let lat1 = lat_deg.to_radians();
    let lon1 = lon_deg.to_radians();
    let lat2 = 21.4225_f64.to_radians();
    let lon2 = 39.8262_f64.to_radians();
    let d_lon = lon2 - lon1;
    let y = d_lon.sin() * lat2.cos();
    let x = lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * d_lon.cos();
    let deg = y.atan2(x).to_degrees().rem_euclid(360.0).round() as u16 % 360;
    let dir = match deg {
        23..=67 => "NE",
        68..=112 => "E",
        113..=157 => "SE",
        158..=202 => "S",
        203..=247 => "SW",
        248..=292 => "W",
        293..=337 => "NW",
        _ => "N",
    };
    (deg, dir)
}

pub fn format_ymd(year: i32, month: u8, day: u8) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn julian_day(year: i32, month: u8, day: u8) -> f64 {
    let mut y = year as f64;
    let mut m = month as f64;
    if m <= 2.0 {
        y -= 1.0;
        m += 12.0;
    }
    let a = (y / 100.0).floor();
    let b = 2.0 - a + (a / 4.0).floor();
    (365.25 * (y + 4716.0)).floor() + (30.6001 * (m + 1.0)).floor() + (day as f64) + b - 1524.5
}

fn sun_declination_and_eot(jd: f64) -> (f64, f64) {
    let d = jd - 2451545.0;
    let g = (357.529 + 0.98560028 * d).to_radians();
    let q = (280.459 + 0.98564736 * d).rem_euclid(360.0);
    let l = (q + 1.915 * g.sin() + 0.020 * (2.0 * g).sin()).to_radians();
    let e = (23.439 - 0.00000036 * d).to_radians();

    let ra = (e.cos() * l.sin()).atan2(l.cos()).to_degrees() / 15.0;
    let ra_norm = ra.rem_euclid(24.0);
    let eot = q / 15.0 - ra_norm; // hours
    let eot = if eot > 12.0 {
        eot - 24.0
    } else if eot < -12.0 {
        eot + 24.0
    } else {
        eot
    };
    let decl = (e.sin() * l.sin()).asin(); // radians
    (decl, eot)
}

fn hour_angle_for_altitude(lat_rad: f64, decl_rad: f64, alt_deg: f64) -> Option<f64> {
    let alt_rad = alt_deg.to_radians();
    let num = alt_rad.sin() - lat_rad.sin() * decl_rad.sin();
    let den = lat_rad.cos() * decl_rad.cos();
    if den.abs() < 1e-9 {
        return None;
    }
    let cos_ha = num / den;
    if !(-1.0..=1.0).contains(&cos_ha) {
        return None;
    }
    Some(cos_ha.acos().to_degrees() / 15.0) // hours
}

pub fn compute_prayer_times(year: i32, month: u8, day: u8, cfg: &PrayerConfig) -> PrayerTimes {
    let jd = julian_day(year, month, day) - cfg.lon / 360.0;
    let (decl, eot) = sun_declination_and_eot(jd);
    let lat_rad = cfg.lat.to_radians();
    let dst_on = effective_dst_active(cfg.tz_offset_min, cfg.dst_mode);
    let effective_tz_min = cfg.tz_offset_min + if dst_on { 60 } else { 0 };
    let tz_hours = (effective_tz_min as f64) / 60.0;

    let dhuhr_hours = 12.0 + tz_hours - cfg.lon / 15.0 - eot;

    let sun_half = hour_angle_for_altitude(lat_rad, decl, -0.833).unwrap_or(6.0);
    let sunrise_hours = dhuhr_hours - sun_half;
    let sunset_hours = dhuhr_hours + sun_half;

    let (fajr_angle, isha_angle, isha_after_maghrib_min) = match cfg.method {
        CalcMethod::Mwl => (18.0, 17.0, None),
        CalcMethod::Isna => (15.0, 15.0, None),
        CalcMethod::Karachi => (18.0, 18.0, None),
        CalcMethod::UmmAlQura => (18.5, 0.0, Some(90.0)),
        CalcMethod::Egyptian => (19.5, 17.5, None),
    };

    let fajr_ha = hour_angle_for_altitude(lat_rad, decl, -fajr_angle).unwrap_or(sun_half + 1.2);
    let fajr_hours = dhuhr_hours - fajr_ha;

    // Asr: shadow factor 1 for Shafi/Maliki/Hanbali, 2 for Hanafi
    let shadow_factor = match cfg.mazhab {
        Mazhab::Shafi => 1.0,
        Mazhab::Hanafi => 2.0,
    };
    let asr_alt_deg = (1.0 / (shadow_factor + (lat_rad - decl).abs().tan())).atan().to_degrees();
    let asr_ha = hour_angle_for_altitude(lat_rad, decl, asr_alt_deg).unwrap_or(3.5);
    let asr_hours = dhuhr_hours + asr_ha;

    let maghrib_hours = sunset_hours;
    let isha_hours = if let Some(mins) = isha_after_maghrib_min {
        maghrib_hours + mins / 60.0
    } else {
        let isha_ha = hour_angle_for_altitude(lat_rad, decl, -isha_angle).unwrap_or(sun_half + 1.2);
        dhuhr_hours + isha_ha
    };

    let to_min = |h: f64| -> i32 { (h * 60.0).round() as i32 };

    PrayerTimes {
        fajr: to_min(fajr_hours),
        sunrise: to_min(sunrise_hours),
        dhuhr: to_min(dhuhr_hours),
        asr: to_min(asr_hours),
        sunset: to_min(sunset_hours),
        maghrib: to_min(maghrib_hours),
        isha: to_min(isha_hours),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dhaka_salah_ordering_and_hanafi_asr_later_than_shafi() {
        let mut cfg = PrayerConfig::default();
        cfg.mazhab = Mazhab::Shafi;
        let shafi = compute_prayer_times(2026, 11, 28, &cfg);
        cfg.mazhab = Mazhab::Hanafi;
        let hanafi = compute_prayer_times(2026, 11, 28, &cfg);

        assert!(shafi.fajr < shafi.sunrise);
        assert!(shafi.sunrise < shafi.dhuhr);
        assert!(shafi.dhuhr < shafi.asr);
        assert!(shafi.asr < hanafi.asr);
        assert!(hanafi.asr < shafi.maghrib);
        assert!(shafi.maghrib < shafi.isha);
    }

    #[test]
    fn r3_auto_dst_resolution_and_os_offset_bounds() {
        // OS UTC offset must be present and within valid IANA bounds (-12h .. +14h).
        let os_off = local_utc_offset_minutes().expect("OS UTC offset available");
        assert!((-720..=840).contains(&os_off), "Unexpected OS offset {os_off}");

        // Auto mode for London (base UTC+0): applies +1h during BST (+60), off during GMT (0).
        assert!(resolve_dst_active_with_os_offset(0, DstMode::Auto, Some(60)));
        assert!(!resolve_dst_active_with_os_offset(0, DstMode::Auto, Some(0)));

        // Auto mode for New York (base UTC-5 = -300): applies +1h during EDT (-240), off during EST (-300).
        assert!(resolve_dst_active_with_os_offset(-300, DstMode::Auto, Some(-240)));
        assert!(!resolve_dst_active_with_os_offset(-300, DstMode::Auto, Some(-300)));

        // Cross-timezone safety: user in London during BST (+60) viewing Dhaka (UTC+6 = +360)
        // must NOT apply UK DST to Dhaka.
        assert!(!resolve_dst_active_with_os_offset(360, DstMode::Auto, Some(60)));

        // Manual overrides always win regardless of OS offset.
        assert!(resolve_dst_active_with_os_offset(360, DstMode::On, Some(0)));
        assert!(!resolve_dst_active_with_os_offset(0, DstMode::Off, Some(60)));
    }
}
