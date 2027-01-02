A model call that an application makes under its own `call_role` no longer receives the session's pending directives,
such as a saved goal. They wait for the agent's next turn. Agent loops with their own role still receive them.
