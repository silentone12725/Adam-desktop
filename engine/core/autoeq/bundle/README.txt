Drop autoeq-presets.bin.gz here to bake AutoEQ presets into the engine (see scripts/build-autoeq-bundle.sh).
Without it the engine behaves as before: the model list and profiles come from autoeq.app, with the 24 h cache.
The file is generated at release time, pinned in autoeq-bundle.lock and never committed.
