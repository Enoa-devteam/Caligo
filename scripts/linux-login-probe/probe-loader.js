// Caligo Linux headed-login research loader (research-only).
//
// Electron is started with LD_PRELOAD=caligo_loader.so. The shim serves an
// in-memory package.json whose "main" points here without modifying the
// official files on disk. This script then chains the official QQ main entry
// and loads the bounded login probe agent into the same headed main process.
(function () {
  'use strict';
  var fs = require('fs');
  var path = require('path');
  var dir = process.env.CALIGO_PROBE_DIR || '/probe';
  function log(msg) {
    try {
      fs.mkdirSync(dir, { recursive: true });
      fs.appendFileSync(path.join(dir, 'loader.log'),
        new Date().toISOString() + ' ' + String(msg).replace(/[\r\n]+/g, ' ').slice(0, 400) + '\n');
    } catch (_) {}
  }
  log('loader-start pid=' + process.pid + ' exec=' + process.execPath + ' argv=' + JSON.stringify(process.argv));
  try {
    require('/opt/QQ/resources/app/application.asar/app_launcher/index.js');
    log('official-main-required');
  } catch (e) {
    log('official-main-error ' + (e && (e.stack || e)));
    throw e;
  }
  try {
    require('/opt/caligo/probe-agent.js');
    log('agent-required');
  } catch (e) {
    log('agent-error ' + (e && (e.stack || e)));
  }
})();
