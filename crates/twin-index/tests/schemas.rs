//! The example schemas load. Riak 2.2.3 accepts them too.

use twin_index::parse_schema;
use twin_model::FieldType;

fn load(name: &str) -> twin_model::Schema {
    let path = format!("{}/tests/fixtures/{name}.xml", env!("CARGO_MANIFEST_DIR"));
    let xml = std::fs::read(&path).unwrap();
    parse_schema(&xml).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn all_schemas_load() {
    let names = [
        "depots",
        "depot_options",
        "warehouses",
        "repairs",
        "repair_lines",
        "frame_orders",
        "paint_jobs",
        "file_exports",
        "part_code_mapping",
        "default_schema",
    ];
    for name in names {
        let s = load(name);
        assert_eq!(s.unique_key, "_yz_id", "{name}");
        assert_eq!(s.field("_yz_rk").unwrap().ty, FieldType::Str, "{name}");
        assert_eq!(
            s.field("anything_else").unwrap().ty,
            FieldType::Ignored,
            "{name}"
        );
        assert_eq!(s.field("x_dts").unwrap().ty, FieldType::Date, "{name}");
        assert!(s.field("x_dts").unwrap().multi_valued, "{name}");
    }
}

#[test]
fn bucket_fields() {
    let s = load("paint_jobs");
    assert_eq!(s.name, "bike_paint_jobs");
    let f = |name: &str| s.field(name).unwrap();
    assert_eq!(f("detail_call_by_mechanic").ty, FieldType::Bool);
    assert_eq!(
        f("detail_step_log_x_id").ty,
        FieldType::Ignored,
        "longest pattern wins"
    );
    assert_eq!(f("detail_depot_id").ty, FieldType::Str);
    assert!(!f("detail_depot_id").multi_valued);
    assert!(f("detail_depot_id").stored, "no stored attribute: stored");
    assert_eq!(f("changed_dt").ty, FieldType::Date);
    assert_eq!(f("count_int").ty, FieldType::Int);

    let s = load("depots");
    assert!(s.field("depot_id").unwrap().multi_valued);

    let s = load("warehouses");
    assert!(s.field("depot_list").unwrap().multi_valued);
    assert_eq!(s.field("is_offsite").unwrap().ty, FieldType::Bool);

    let s = load("frame_orders");
    assert!(s.field("detail_frame_sizes").unwrap().multi_valued);
    assert_eq!(
        s.field("detail_frame_first_in_line").unwrap().ty,
        FieldType::Bool
    );

    let s = load("file_exports");
    assert_eq!(s.field("finished_dt").unwrap().ty, FieldType::Date);
}
