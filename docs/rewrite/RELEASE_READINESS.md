# Release readiness

No candidate artifacts or Stable release yet. The optional development
[native diagnostic](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50750085097)
passed on three hosted runner lanes at `a29dcab1b745cdca8fb05b4ebb0d575d20ee832e`.
That proves compilation and platform-qualified prototype tests/lint only.
Native IPC, GUI, real upgrade and live integrations remain NOT_RUN. Mandatory core, security, MCP,
installer, jobs, migration and regression evidence is outstanding. Optional
external live integrations are NOT_RUN without credentials, never silently PASS.

Publish only after release-equivalent engineering gates, independent review and
verification of exact build inputs and downloadable outputs. Treat the earlier
permission to proceed to release as subject to preserving v4 contracts and
security, without changing stable-branch or existing release data outside scope.
