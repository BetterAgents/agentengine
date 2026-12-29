# agentengine-mod-derive

`#[derive(Keep)]` saves the named fields of a mod as an object. Use `#[keep(skip)]` on
temporary fields. Nonfinite floats fail the save and the diagnostic names the field.
See [agentengine-mod](../mod-guest) for the guest API and tests.
