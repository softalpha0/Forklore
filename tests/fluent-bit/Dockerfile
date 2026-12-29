# The official Fluent Bit, unchanged, with a shell beside it: a machine needs one to start two programs.
FROM mirror.gcr.io/library/busybox:1.37-musl AS shell
FROM mirror.gcr.io/fluent/fluent-bit:5.2.2@sha256:eea52a2acac36efb36a1c19b14adce3b739ac2fe75aaa1a2cb6947a314db4caa
COPY --from=shell /bin/ /usr/bin/
COPY agent.yaml central.yaml /fluent-bit/etc/
COPY writer /writer
