### Fixed

- A New Task started while an inactive workspace was being deleted could reuse that workspace and have it deleted from under the new task. Deletion now takes the workspace out of reuse first, and refuses one that a task has just claimed.
