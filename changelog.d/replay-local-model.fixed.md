- A recorded run with a self-hosted model can be replayed. The recording keeps
  what the model server said about its tool support, without the server's
  address, and a replay uses it instead of refusing the check. Record such a run
  again to replay it.
- A replay in a moved workspace asks the host about its own copy of the files.
  Before, `host_call` and `host_tool_call` named the recorded folder.
