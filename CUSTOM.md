# BitChord Custom

The Windows source branch is [custom-v4](../../tree/custom-v4). Start changes there. The main branch hosts the release workflow. Run Custom Windows updates on main to publish immediately after a custom change. Otherwise the scheduled job checks every six hours.

The updater uses this fork's stable releases. Windows x64 setup only, unsigned. The fourth version component identifies a workflow run. A conflict or failed guard blocks publication. Resolve conflicts on custom-v4 and rerun the main workflow. Never replace custom-v4 with upstream main.

The first port uses LoserDenji/Bitchord-Desktop-Revived v4.0.0 and the custom changes from 3835ea32..d2bd7d0c. The default strip mini player contains the custom queue. Pill mode is a separate upstream option.
