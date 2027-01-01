// Caligo Linux login loader (product P2).
//
// Loaded through the shared LD_PRELOAD package.json shim. It chains the
// official QQ main entry first, then loads the bounded login observer agent
// into the same headed Electron main process. Official files on disk are not
// modified; only fixed lifecycle labels are logged.
(function () {
  'use strict';
  function log(message) {
    try {
      process.stderr.write('[caligo-login-loader] ' + String(message).replace(/[\r\n]+/g, ' ').slice(0, 200) + '\n');
    } catch (_) {}
  }
  log('start pid=' + process.pid);
  try {
    require('/opt/QQ/resources/app/application.asar/app_launcher/index.js');
    log('official-main-required');
  } catch (error) {
    log('official-main-failed name=' + String((error && error.name) || 'error').slice(0, 64));
    throw error;
  }
  try {
    require(process.env.CALIGO_LOGIN_AGENT || '/opt/caligo/login-agent.js');
    log('agent-required');
  } catch (error) {
    log('agent-failed name=' + String((error && error.name) || 'error').slice(0, 64));
  }
  try {
    require(process.env.CALIGO_BRIDGE_AGENT || '/opt/caligo/bridge-agent.js');
    log('bridge-agent-required');
  } catch (error) {
    log('bridge-agent-failed name=' + String((error && error.name) || 'error').slice(0, 64));
  }
})();
