- **Provider audit lists in the catalog no longer carry dates or an issue.**
  `reviewed_on`, `expires_on`, and `tracking_issue` are gone from
  `[usage_accounting_audit]` and `[data_controls_audit]`. In the
  `harn-provider-catalog` crate, `validate_usage_accounting_audit` and
  `validate_data_controls_audit` no longer take a date.

  Migration: delete the three fields from a catalog overlay that sets them,
  and drop the date argument.

  ```rust
  validate_usage_accounting_audit(&config, "2027-01-01"); // before
  validate_usage_accounting_audit(&config);               // after
  ```
