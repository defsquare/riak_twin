//! The indexes the harness creates: their own fields, the part every schema shares, and the
//! type of every field the harness uses.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    Bool,
    Int,
    Date,
}

/// A field the documents carry and the queries use. Fields not declared here are dropped by
/// the catch-all `*` of the schema.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub multi: bool,
}

const fn f(name: &'static str, kind: Kind) -> Field {
    Field {
        name,
        kind,
        multi: false,
    }
}

const fn m(name: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Str,
        multi: true,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Index {
    RepairLines,
    FrameOrders,
    PaintJobs,
}

pub const INDEXES: [Index; 3] = [Index::RepairLines, Index::FrameOrders, Index::PaintJobs];

impl Index {
    /// Index and bucket name without the run prefix.
    pub fn base(self) -> &'static str {
        match self {
            Index::RepairLines => "repair_lines",
            Index::FrameOrders => "frame_orders",
            Index::PaintJobs => "paint_job",
        }
    }

    pub fn key_prefix(self) -> &'static str {
        match self {
            Index::RepairLines => "l",
            Index::FrameOrders => "w",
            Index::PaintJobs => "p",
        }
    }

    pub fn schema_fields(self) -> &'static str {
        match self {
            Index::RepairLines => REPAIR_LINES,
            Index::FrameOrders => FRAME_ORDERS,
            Index::PaintJobs => PAINT_JOBS,
        }
    }

    /// The indexed fields documents carry, declared or matched by a dynamic field.
    pub fn fields(self) -> &'static [Field] {
        match self {
            Index::RepairLines => REPAIR_LINES_FIELDS,
            Index::FrameOrders => FRAME_ORDERS_FIELDS,
            Index::PaintJobs => PAINT_JOBS_FIELDS,
        }
    }

    pub fn schema_xml(self, name: &str) -> String {
        full_schema(name, self.schema_fields())
    }
}

use Kind::*;

const REPAIR_LINES_FIELDS: &[Field] = &[
    f("type", Str),
    f("repair_stage", Str),
    f("detail_public_status_id", Str),
    f("detail_opened_by_id", Str),
    f("detail_opened_by_name", Str),
    f("detail_docket_number", Str),
    f("detail_rider_id", Str),
    f("detail_part_family_id", Str),
    f("detail_part_code_id", Str),
    f("detail_sourcing_kind_id", Str),
    f("detail_sourcing_target_depot_id", Str),
    f("detail_sourcing_target_depot_label", Str),
    f("detail_rushed", Bool),
    f("detail_resent", Bool),
    f("detail_depot_id", Str),
    f("detail_ticket_id", Str),
    f("detail_ready", Bool),
    f("detail_call_by_mechanic", Bool),
    f("detail_received_dt", Date),
    f("changed_dt", Date),
    f("last_changed_dt", Date),
    f("received_date_int", Int),
    f("note_str", Str),
];

const FRAME_ORDERS_FIELDS: &[Field] = &[
    f("type", Str),
    f("repair_stage", Str),
    f("detail_opened_by_id", Str),
    f("detail_depot_id", Str),
    f("detail_depot_country", Str),
    f("detail_region_group", Str),
    f("detail_rider_id", Str),
    f("detail_docket_number", Str),
    f("detail_part_chosen_stock", Str),
    f("detail_part_code", Str),
    f("detail_public_status_id", Str),
    f("detail_frame_model", Str),
    m("detail_frame_styles"),
    m("detail_frame_sizes"),
    m("detail_frame_paints"),
    m("detail_frame_tubings"),
    m("detail_frame_trims"),
    f("detail_frame_accepts_variant", Bool),
    f("detail_frame_first_in_line", Bool),
    f("detail_frame_closing_reason_id", Str),
    f("detail_frame_grade", Str),
    f("detail_received_dt", Date),
    f("detail_frame_deadline_dt", Date),
    f("changed_dt", Date),
    f("received_date_int", Int),
    Field {
        name: "events_dts",
        kind: Date,
        multi: true,
    },
];

const PAINT_JOBS_FIELDS: &[Field] = &[
    f("repair_stage", Str),
    f("detail_call_by_mechanic", Bool),
    f("detail_docket_number", Str),
    f("detail_process", Str),
    f("detail_paint_order_id", Str),
    f("detail_rider_id", Str),
    f("detail_depot_id", Str),
    f("detail_paint_ordered_dt", Date),
    f("detail_received_dt", Date),
    f("amount_int", Int),
    f("ok_bool", Bool),
];

const REPAIR_LINES: &str = r#"    <field name="type"                             type="string"  multiValued="false" indexed="true" />
    <field name="repair_stage"                     type="string"  multiValued="false" indexed="true" />
    <field name="detail_public_status_id" type="string"  multiValued="false" indexed="true" />
    <field name="detail_opened_by_id"             type="string"  multiValued="false" indexed="true" />
    <field name="detail_opened_by_name"           type="string"  multiValued="false" indexed="true" />
    <field name="detail_docket_number"        type="string"  multiValued="false" indexed="true" />
    <field name="detail_rider_id"               type="string"  multiValued="false" indexed="true" />
    <field name="detail_part_family_id"         type="string"  multiValued="false" indexed="true" />
    <field name="detail_part_code_id"            type="string"  multiValued="false" indexed="true" />
    <field name="detail_sourcing_kind_id"     type="string"  multiValued="false" indexed="true" />
    <field name="detail_sourcing_target_depot_id"    type="string" multiValued="false" indexed="true" />
    <field name="detail_sourcing_target_depot_label" type="string" multiValued="false" indexed="true" />
    <field name="detail_rushed"                    type="boolean" multiValued="false" indexed="true" />
    <field name="detail_resent"                   type="boolean" multiValued="false" indexed="true" />
    <field name="detail_depot_id"                  type="string"  multiValued="false" indexed="true" />
    <field name="detail_ticket_id"                type="string"  multiValued="false" indexed="true" />
    <field name="detail_ready"                 type="boolean" multiValued="false" indexed="true" />
    <field name="detail_call_by_mechanic"         type="boolean" multiValued="false" indexed="true" />
"#;

const FRAME_ORDERS: &str = r#"    <field name="type"                             type="string"  multiValued="false" indexed="true" />
    <field name="repair_stage"                     type="string"  multiValued="false" indexed="true" />
    <field name="detail_opened_by_id"             type="string"  multiValued="false" indexed="true" />
    <field name="detail_depot_id"                  type="string"  multiValued="false" indexed="true" />
    <field name="detail_depot_country"             type="string"  multiValued="false" indexed="true" />
    <field name="detail_region_group"          type="string"  multiValued="false" indexed="true" />
    <field name="detail_rider_id"               type="string"  multiValued="false" indexed="true" />
    <field name="detail_docket_number"        type="string"  multiValued="false" indexed="true" />
    <field name="detail_part_chosen_stock"    type="string"  multiValued="false" indexed="true" />
    <field name="detail_part_code"               type="string"  multiValued="false" indexed="true" />
    <field name="detail_public_status_id" type="string"  multiValued="false" indexed="true" />
    <field name="detail_frame_model"                type="string"  multiValued="false" indexed="true" />
    <field name="detail_frame_styles"          type="string"  multiValued="true"  indexed="true" />
    <field name="detail_frame_sizes"                type="string"  multiValued="true"  indexed="true" />
    <field name="detail_frame_paints"               type="string"  multiValued="true"  indexed="true" />
    <field name="detail_frame_tubings"            type="string"  multiValued="true"  indexed="true" />
    <field name="detail_frame_trims"           type="string"  multiValued="true"  indexed="true" />
    <field name="detail_frame_accepts_variant"   type="boolean" multiValued="false" indexed="true" />
    <field name="detail_frame_first_in_line"             type="boolean" multiValued="false" indexed="true" />
    <field name="detail_frame_closing_reason_id"   type="string"  multiValued="false" indexed="true" />
    <field name="detail_frame_grade"        type="string"  multiValued="false" indexed="true" />
"#;

const PAINT_JOBS: &str = r#"    <field        name="repair_stage"               type="string"   indexed="true"  multiValued="false" />
    <field        name="detail_call_by_mechanic"   type="boolean"  indexed="true"  multiValued="false" />
    <field        name="detail_docket_number"  type="string"   indexed="true"  multiValued="false" />
    <field        name="detail_process"            type="string"   indexed="true"  multiValued="false" />
    <dynamicField name="*_id"                       type="string"   indexed="true"  multiValued="false"  stored="true"/>
    <dynamicField name="detail_step_log_*"          type="ignored" />
"#;

/// A whole schema: the given fields, those Riak requires, dynamic fields and types.
pub fn full_schema(name: &str, schema: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" ?>
<schema name="{name}" version="1.5">
<fields>
{schema}  <!-- All of these fields are required by Riak Search -->
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>

  <!-- Dynamic field definitions -->
  <dynamicField name="*_int"    type="int"     indexed="true"  stored="true"/>
  <dynamicField name="*_str"    type="string"  indexed="true"  stored="true"/>
  <dynamicField name="*_bool"   type="boolean" indexed="true"  stored="true"/>
  <dynamicField name="*_ts"     type="int"     indexed="true"  stored="true"/>
  <dynamicField name="*_dt"     type="date"    indexed="true"  stored="true"/>
  <dynamicField name="*_dts"    type="date"    indexed="true"  stored="true"  multiValued="true"/>

  <!-- catch-all field -->
  <dynamicField name="*" type="ignored"  />
</fields>

<uniqueKey>_yz_id</uniqueKey>

<types>

  <fieldType name="string"  class="solr.StrField" sortMissingLast="true" />
  <fieldType name="int"     class="solr.TrieIntField" sortMissingLast="true" />
  <fieldType name="date"    class="solr.TrieDateField" sortMissingLast="true" />
  <fieldType name="boolean" class="solr.BoolField" sortMissingLast="true"/>

  <!-- YZ String: Used for non-analyzed fields -->
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true" />
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField" />
</types>
</schema>
"#
    )
}
