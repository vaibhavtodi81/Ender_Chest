DROP TABLE IF EXISTS kiosk_devices;
DELETE FROM app_settings WHERE key = 'kiosk_timeout_seconds';
