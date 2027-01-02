- **An unknown workflow stage option is an error that names it.** It used to be
  ignored. In `std/agents`, `stage_prompt` takes `harness.llm` first. In
  `harn-vm`, `WorkflowNode` has a public `context` field and
  `prepare_workflow_stage_prompt` a `stage_context` argument.

  Migration: correct or remove the option the error names, and put your own data
  under `metadata`.

  ```harn
  workflow({act: {mode: "llm", ticket: 42}})               // before
  workflow({act: {mode: "llm", metadata: {ticket: 42}}})   // after
  ```
