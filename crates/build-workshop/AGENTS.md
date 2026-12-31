# build-workshop

Orchestrates Cargo compilation and single-platform desktop bundle assembly for the Workshop binary. Release workflows and cross-platform installer packaging live in the upstream distribution repository rather than here. Every first-party Plugin links statically into the desktop binary, so neither build mode copies dynamic libraries beside the executable.
