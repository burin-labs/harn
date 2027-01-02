- **An object sent as JSON text is accepted where a tool asks for an object.**
  Some models send the object in quotes, and the call was refused. The text has
  to be one complete JSON object, and a tool that also takes text still gets the
  text.
