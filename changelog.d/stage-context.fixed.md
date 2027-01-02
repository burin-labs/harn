- **A workflow stage's `context` reaches the model.** The context given to a
  stage of `workflow(...)` or `workflow_graph(...)` was dropped; now the stage's
  request carries it. In `workflow(...)` a stage's own `provider`, `model`,
  `model_tier`, `temperature` and `max_tokens` also count now. `run_stage` and
  `stage_prompt` work again.
