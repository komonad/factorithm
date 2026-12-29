//! Independently measure pole prototypes and their effective boundaries.
use super::*;

#[test]
#[ignore = "checks electric footprints, wire reach and blueprint copper edges"]
fn every_pole_quality() -> Result<()> {
    let table: Value = serde_json::from_str(include_str!("../../resources/poles.json")).unwrap();
    let mut cases = Vec::new();
    for (name, grades) in table.as_object().unwrap() {
        for (grade, prop) in grades.as_object().unwrap() {
            let radius = num(&prop["supply"])?;
            let a = radius.floor() as i32;
            let z = (2. * radius) as i32 - a - 1;
            cases.push(json!({"name":name,"quality":grade,"tests":[
                ["inserter",-a,-a],["inserter",-a-1,-a],
                ["inserter",z,z],["inserter",z,z+1],
                ["assembling-machine-3",-a-1,z+1],["assembling-machine-3",z+2,-a-1]
            ]}));
        }
    }
    let v = Lab::new("power-geometry")?.benchmark(
        include_str!("lua/power_geometry.lua"),
        &json!(cases),
        31,
        true,
    )?;
    let observations = rows(&v)?;
    assert_eq!(cases.len(), observations.len());
    for (input, r) in cases.iter().zip(observations) {
        let table = &table[text(&r["name"])?][text(&r["quality"])?];
        assert_eq!(r["name"], input["name"]);
        assert_eq!(r["quality"], input["quality"]);
        for k in ["supply", "reach", "size"] {
            assert_eq!(num(&r[k])?, num(&table[k])?, "{input}");
        }
        assert_eq!(
            r["covered"],
            json!([true, false, true, false, true, false]),
            "{input}"
        );
        assert_eq!(r["degree"], 8, "{input}");
        assert_eq!(r["restored"], r["degree"], "{input}");
        assert!(integer(&r["degree"])? > integer(&r["auto"])?);
        let limit = num(&table["reach"])?.powi(2);
        for s in rows(&r["samples"])? {
            assert_eq!(
                s[2],
                num(&s[0])?.powi(2) + num(&s[1])?.powi(2) <= limit,
                "{input} · {s}"
            );
        }
    }
    Ok(())
}
