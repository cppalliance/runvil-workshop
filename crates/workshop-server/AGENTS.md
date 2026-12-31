# workshop-server

Composes the HTTP router, socket loops, speech endpoints, static asset serving, and registered subsystems into the embeddable Workshop server. Native desktop windows stay in the shell crate, and process-global tracing initialization belongs exclusively to the embedding binary. Subsystems communicate through the registry rather than passing handles across constructors. One task owns each socket connection while agent conversations outlive individual sockets.
