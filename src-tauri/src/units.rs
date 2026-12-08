//! Unit conversion for the calculator row (plan 0.4 §4.3): `10 km in mi`, `72 f to c`.

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Length,
    Mass,
    Volume,
    Data,
    Time,
    Speed,
    Temp,
}

/// (names, the first being the short one shown; kind; size in the kind's base unit).
/// Temperatures use `to_kelvin` instead of the factor. Data sizes are 1024-based, like Explorer.
const UNITS: &[(&[&str], Kind, f64)] = &[
    (&["mm", "millimeter", "millimeters", "millimetre", "millimetres"], Kind::Length, 0.001),
    (&["cm", "centimeter", "centimeters", "centimetre", "centimetres"], Kind::Length, 0.01),
    (&["m", "meter", "meters", "metre", "metres"], Kind::Length, 1.0),
    (&["km", "kilometer", "kilometers", "kilometre", "kilometres"], Kind::Length, 1000.0),
    (&["in", "inch", "inches"], Kind::Length, 0.0254),
    (&["ft", "foot", "feet"], Kind::Length, 0.3048),
    (&["yd", "yard", "yards"], Kind::Length, 0.9144),
    (&["mi", "mile", "miles"], Kind::Length, 1609.344),
    (&["g", "gram", "grams"], Kind::Mass, 0.001),
    (&["kg", "kilogram", "kilograms"], Kind::Mass, 1.0),
    (&["oz", "ounce", "ounces"], Kind::Mass, 0.028349523125),
    (&["lb", "lbs", "pound", "pounds"], Kind::Mass, 0.45359237),
    (&["ml", "milliliter", "milliliters", "millilitre", "millilitres"], Kind::Volume, 0.001),
    (&["l", "liter", "liters", "litre", "litres"], Kind::Volume, 1.0),
    (&["floz"], Kind::Volume, 0.0295735295625),
    (&["cup", "cups"], Kind::Volume, 0.2365882365),
    (&["gal", "gallon", "gallons"], Kind::Volume, 3.785411784),
    (&["b", "byte", "bytes"], Kind::Data, 1.0),
    (&["kb"], Kind::Data, 1024.0),
    (&["mb"], Kind::Data, 1048576.0),
    (&["gb"], Kind::Data, 1073741824.0),
    (&["tb"], Kind::Data, 1099511627776.0),
    (&["s", "sec", "secs", "second", "seconds"], Kind::Time, 1.0),
    (&["min", "mins", "minute", "minutes"], Kind::Time, 60.0),
    (&["h", "hr", "hrs", "hour", "hours"], Kind::Time, 3600.0),
    (&["day", "days"], Kind::Time, 86400.0),
    (&["week", "weeks"], Kind::Time, 604800.0),
    (&["kmh", "km/h", "kph"], Kind::Speed, 1.0 / 3.6),
    (&["mph"], Kind::Speed, 0.44704),
    (&["ms", "m/s"], Kind::Speed, 1.0), // metres per second, not milliseconds
    (&["c", "celsius"], Kind::Temp, 0.0),
    (&["f", "fahrenheit"], Kind::Temp, 0.0),
    (&["k", "kelvin"], Kind::Temp, 0.0),
];

fn unit(name: &str) -> Option<(&'static str, Kind, f64)> {
    UNITS.iter().find(|(names, _, _)| names.contains(&name)).map(|(names, kind, f)| (names[0], *kind, *f))
}

fn to_kelvin(v: f64, u: &str) -> f64 {
    match u {
        "c" => v + 273.15,
        "f" => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    }
}

fn from_kelvin(k: f64, u: &str) -> f64 {
    match u {
        "c" => k - 273.15,
        "f" => (k - 273.15) * 9.0 / 5.0 + 32.0,
        _ => k,
    }
}

/// `<number> <unit> in|to <unit>` → (value, target unit's short name). None for anything else,
/// so app names and plain numbers are never taken over.
pub fn convert(query: &str) -> Option<(f64, String)> {
    let lower = query.to_lowercase();
    let [n, from, sep, to] = lower.split_whitespace().collect::<Vec<_>>()[..] else { return None };
    let v: f64 = n.parse().ok().filter(|v: &f64| v.is_finite())?;
    if sep != "in" && sep != "to" {
        return None;
    }
    let ((from, kf, ff), (to, kt, ft)) = (unit(from)?, unit(to)?);
    if kf != kt {
        return None;
    }
    let out = if kf == Kind::Temp { from_kelvin(to_kelvin(v, from), to) } else { v * ff / ft };
    out.is_finite().then(|| (out, to.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(q: &str, want: f64, unit: &str) {
        let (v, u) = convert(q).unwrap_or_else(|| panic!("{q}: no conversion"));
        assert!((v - want).abs() <= want.abs() * 1e-9 + 1e-12, "{q}: {v} != {want}");
        assert_eq!(u, unit, "{q}");
    }

    #[test]
    fn converts_each_kind() {
        close("10 km in mi", 6.213711922373339, "mi");
        close("72 f to c", 22.22222222222222, "c");
        close("0 c in k", 273.15, "k");
        close("1 gb in mb", 1024.0, "mb");
        close("5 lb in kg", 2.26796185, "kg");
        close("1 gal in l", 3.785411784, "l");
        close("90 min in h", 1.5, "h");
        close("100 kmh in mph", 62.13711922373339, "mph");
        close("1 kilometer to meters", 1000.0, "m");
        close("2.5 FT IN CM", 76.2, "cm");
        close("-40 c to f", -40.0, "f");
    }

    #[test]
    fn rejects_non_conversions() {
        for q in ["2048", "7-Zip", "10 km", "5 kg in m", "in mi", "ten km in mi", "10 parsecs in mi", "10 km in", "inf km in mi", "nan c in f", ""] {
            assert_eq!(convert(q), None, "{q}");
        }
    }
}
