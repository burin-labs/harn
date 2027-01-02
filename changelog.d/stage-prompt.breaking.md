- **A workflow stage works on its own `prompt`.** The prompt used to be ignored
  and every stage was sent the run's task. Now the prompt is the instruction and
  the run's task follows as background, also for the nodes of a task plan, map
  items, subagents and retries.

  Migration: remove a stage's `prompt` if the stage should work on the run's task.

- **An unknown option beside the stages of a workflow is an error that names
  it.** It used to be ignored. This includes a model setting other than
  `provider`, `model`, `model_tier`, `tier`, `temperature` and `max_tokens`.

  Migration: move model settings into the stage's `model_policy`, and put your
  own data under `metadata`.

  ```harn
  workflow({act: {mode: "llm"}, top_p: 0.5})                    // before
  workflow({act: {mode: "llm", model_policy: {top_p: 0.5}}})    // after
  ```
