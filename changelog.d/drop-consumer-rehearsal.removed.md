- **Releases no longer wait for a rehearsal in a downstream repository.** A
  release candidate passes on Harn's own checks: dependency security, full-suite
  CI, the signed builds, the release audit, smoke tests, and native
  qualification. `promote-release.yml` takes only a commit and an optional
  candidate run, and publishes only a completed, successful candidate.
