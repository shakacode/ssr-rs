module.exports.render = ({url, jsonData, hydrationData}) => `<!DOCTYPE html>
<html>
<head><meta charset="utf-8"><title>Benchmark</title></head>
<body>
<div id="app">${jsonData}</div>
<script>window.__DATA__=${hydrationData}</script>
</body>
</html>`;
