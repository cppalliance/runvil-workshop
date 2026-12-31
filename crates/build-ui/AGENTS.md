# build-ui

Bundles a UI package's TypeScript and stylesheet entries plus static assets into Cargo's build output directory. Runtime asset serving belongs to the server crate, and package dependency installation stays an explicit prerequisite outside the build script. Generated assets write exclusively to Cargo's output directory so builds keep the working tree clean. Code-split builds content-hash emitted scripts and stylesheets and stamp an asset manifest.
