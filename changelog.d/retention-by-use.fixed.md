- Session retention counts from a session's last change instead of its creation,
  so an old session that is still used stays. Sessions linked by
  `parent_session_id` stay or go together, and a sweep covers every session
  instead of the first 1,000.
