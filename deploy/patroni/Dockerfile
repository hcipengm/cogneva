FROM m.daocloud.io/docker.io/library/postgres:16-alpine
RUN sed -i 's#dl-cdn.alpinelinux.org#mirrors.tuna.tsinghua.edu.cn#g' /etc/apk/repositories \
 && apk add --no-cache python3 py3-pip libpq \
 && pip3 install --no-cache-dir --break-system-packages -i https://pypi.tuna.tsinghua.edu.cn/simple 'patroni[kubernetes]' psycopg2-binary
