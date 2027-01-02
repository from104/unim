# 저장소 색인을 만드는 도구만 담는다 (apt-ftparchive, createrepo_c).
FROM debian:13-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends apt-utils createrepo-c rpm-common >/dev/null
