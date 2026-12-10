# Zef — развёртывание на двух серверах

Схема:

```
                          zef.r-o-o-t.net (host-nginx, certbot)
                                     │
        ┌────────────────────────────▼───────────────────────────┐
        │  СЕРВЕР 1 — 192.168.0.102                              │
        │  docker compose (deploy/server1):                      │
        │    nginx ──► backend ──► qBittorrent (torr.r-o-o-t.net)│
        │       ▲          │                                     │
        └───────┼──────────┼─────────────────────────────────────┘
                │          │  HTTP: 4041 (транскодер тянет исходники
                │          │         через 192.168.0.102:1091)
        ┌───────┼──────────▼─────────────────────────────────────┐
        │  СЕРВЕР 2 — 192.168.0.116                              │
        │  docker compose (deploy/server2):                      │
        │    zef-transcoder (FFmpeg + HLS)                       │
        └────────────────────────────────────────────────────────┘
```

qBittorrent **не входит** в этот compose — он уже развёрнут на сервере 1
(`https://torr.r-o-o-t.net`); backend обращается к нему по URL из `.env`, а
каталог загрузок монтируется в контейнер backend только на чтение.

Общий файловый доступ **не нужен**: транскодер забирает исходник по HTTP
с capability-токеном (`/api/internal/*`, Range-запросы — перемотка работает),
а готовый артефакт backend скачивает по манифесту.

Требования на обоих серверах: Docker + плагин docker compose, git.
Клонируется один и тот же репозиторий — сборка идёт на месте.

```bash
sudo apt-get install -y docker.io docker-compose-v2 git   # Debian/Ubuntu
sudo usermod -aG docker $USER && newgrp docker            # без sudo
```

---

## Шаг 0 — секреты (один раз, локально)

```bash
openssl rand -hex 32   # → TRANSCODER_TOKEN   (одинаков для обоих серверов)
openssl rand -hex 32   # → ZEF_INTERNAL_TOKEN (только сервер 1)
```

## Сервер 1 — backend + frontend

```bash
git clone https://github.com/Taiidzy/Zef.git
cd Zef/deploy/server1

cp .env.example .env
vi .env        # вставьте два секрета + пароль qBittorrent

sudo mkdir -p /mnt/storage2/zef/data   # DATA_DIR должен существовать до первого старта

docker compose up -d --build  # сборка backend + nginx
```

### Существующий qBittorrent (torr.r-o-o-t.net)

Отдельная настройка не нужна — backend уже направлен на твой инстанс
(`QBITTORRENT_URL` в `.env`), пароль задаётся там же (`QBITTORRENT_PASSWORD`)
либо позже в **Настройки → qBittorrent** внутри Zef (хранится в БД).
Каталог загрузок монтируется в контейнер backend **только на чтение** —
Zef читает исходники, а удаление идёт только через qBittorrent API.

Проверка связи backend ↔ qB (после старта):

```bash
docker compose exec backend sh -c 'wget -qO- --header="Referer: https://torr.r-o-o-t.net" https://torr.r-o-o-t.net/api/v2/app/version || echo "qB недоступен из контейнера"'
```

Если недоступен — вероятна «петля» hairpin NAT (домен указывает на внешний
IP, а сервер за NAT): замените `QBITTORRENT_URL` на внутренний адрес
(например `http://192.168.0.102`).

### Host-nginx + HTTPS (домен zef.r-o-o-t.net)

```bash
sudo cp deploy/server1/nginx-site.conf /etc/nginx/sites-available/zef
sudo ln -s /etc/nginx/sites-available/zef /etc/nginx/sites-enabled/zef
sudo nginx -t && sudo systemctl reload nginx
```

- **Если домен публичен** (резолвится в публичный IP этого сервера, порты
  80/443 открыты/проброшены):

  ```bash
  sudo certbot --nginx -d zef.r-o-o-t.net
  # после выпуска сертификата:
  vi .env            # ZEF_COOKIE_SECURE=true
  docker compose up -d backend nginx
  ```

- **Если домен только в LAN / без проброса** — HTTP работает и так:
  `http://zef.r-o-o-t.net` или `http://192.168.0.102:1091` напрямую,
  host-nginx не обязателен, `ZEF_COOKIE_SECURE=false`.

### Проверка сервера 1

```bash
curl -fsS http://127.0.0.1:1091/ >/dev/null && echo "frontend OK"
curl -fsS http://127.0.0.1:1091/api/auth/status && echo " backend OK"
docker compose ps        # backend, nginx — running
```

Откройте сайт → страница первоначальной регистрации → создайте администратора.

## Сервер 2 — транскодер

```bash
git clone https://github.com/Taiidzy/Zef.git
cd Zef/deploy/server2

cp .env.example .env
vi .env        # TRANSCODER_TOKEN — тот же, что на сервере 1

docker compose up -d --build
```

### Сервер 2 — GPU (NVENC)

Конвертация идёт на видеокарте (NVENC) вместо CPU: импорт фильмов и живые
сегменты становятся заметно быстрее. Без GPU-настройки сервис спокойно
работает на CPU — `TRANSCODER_VIDEO_ENCODER=auto` сам пробует NVENC и
откатывается на `libx264`, если устройства не видно (это видно в
`/healthz` по полю `encoder` и в логах предупреждением).

**1. NVIDIA Container Toolkit** (один раз, нужен root):

```bash
curl -fsSL https://nvidia.github.io/libnvidia-container/gpgkey \
  | sudo gpg --dearmor -o /usr/share/keyrings/nvidia-container-toolkit-keyring.gpg
curl -s -L https://nvidia.github.io/libnvidia-container/stable/deb/nvidia-container-toolkit.list \
  | sed 's#deb https://#deb [signed-by=/usr/share/keyrings/nvidia-container-toolkit-keyring.gpg] https://#g' \
  | sudo tee /etc/apt/sources.list.d/nvidia-container-toolkit.list
sudo apt-get update
sudo apt-get install -y nvidia-container-toolkit

sudo nvidia-ctk runtime configure --runtime=docker   # добавляет runtime nvidia
sudo systemctl restart docker
```

**2. Старт с GPU-оверлеем** (важно: оба файла `-f`):

```bash
cd Zef/deploy/server2
docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d --build
```

**3. Проверка:**

```bash
curl -s http://192.168.0.116:4041/healthz | grep encoder
# → "encoder": "h264_nvenc"   (GPU работает)
# → "encoder": "libx264"      (GPU не виден — смотрите docker compose logs transcoder)
```

> При обновлении всегда передавайте оба `-f`-файла: обычный
> `docker compose up -d` пересоздаст контейнер уже без GPU.

### Файрвол (сервер 2)

К API транскодера должен обращаться **только сервер 1** (порт привязан к
IP `192.168.0.116`, это уже ограничивает прослушку; дополнительно):

```bash
sudo ufw allow from 192.168.0.102 to any port 4041 proto tcp
sudo ufw enable
```

### Проверка сервера 2 (с сервера 1)

```bash
curl -fsS http://192.168.0.116:4041/healthz && echo "transcoder OK"
```

## Сквозная проверка

1. В Zef: **Настройки → Хранилище → Сервис транскодирования** — статус
   «доступен».
2. API (нужен залогиненный curl с CSRF):

   ```bash
   curl -b cookies.txt https://zef.r-o-o-t.net/api/transcoder/status
   curl -b cookies.txt https://zef.r-o-o-t.net/api/player/film/<id>/playback
   # в ответе: "playback_engine": "transcode", "transcode_error": null
   ```

3. Откройте фильм — плеер должен пойти через транскодер; ошибки смотрите в
   `docker compose logs backend` (типично: `server_transcode`/`ZEF_INTERNAL_BASE_URL`
   указывают на 127.0.0.1, или сервер 2 не дотягивается до `192.168.0.102:1091`).

## Шпаргалка по переменным

| Где | Переменная | Значение |
|---|---|---|
| server1 | `transcode` | `true` — импорт/конвертация идут на сервер 2 |
| server1 | `TRANSCODING_ENABLED` | `true` — и живой просмотр идёт через сервер 2 (`false` — только готовый HLS/Direct Play) |
| server1 | `server_transcode` | `192.168.0.116` (LAN-адрес сервера 2) |
| server1 | `ZEF_INTERNAL_BASE_URL` | `http://192.168.0.102:1091` — откуда сервер 2 тянет исходники |
| server1 + server2 | `TRANSCODER_TOKEN` | один и тот же общий секрет |
| server1 | `ZEF_INTERNAL_TOKEN` | capability-токен внутреннего endpoint'а |
| server1 | `DATA_DIR` | `/mnt/storage2/zef/data` — медиатека, SQLite, постеры |
| server1 | `QBITTORRENT_URL` | `https://torr.r-o-o-t.net` — существующий qBittorrent |
| server1 | `QB_DOWNLOADS_DIR` | `/home/taiidzy/qbittorrent/downloads` — монтируется `:ro` |
| server1 | `ZEF_COOKIE_SECURE` | `true` только за HTTPS |

## Обновление

```bash
# на каждом сервере
cd Zef && git pull
cd deploy/server1 && docker compose up -d --build   # или server2
# сервер 2 с GPU (если используется) — оба файла:
#   docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d --build
```

При `transcode=true` недоступность сервера 2 **не даёт тихого отката** на
локальный FFmpeg: импорт/конвертация падают с ошибкой (так задумано —
администратор явно выбрал внешний транскодер), а просмотр откатывается на
подготовленный HLS с указанием причины в диагностике плеера.
