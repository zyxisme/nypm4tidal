'use strict';
'require view';
'require uci';
'require poll';

function endpoint() {
	var listen = uci.get('nypm4tidal', 'main', 'listen') || '';
	var port = listen.match(/:(\d+)$/);
	// public_url is for MPD, not for this browser.
	return port ? window.location.protocol + '//' + window.location.hostname + ':' + port[1] : '';
}

async function request(base, path, method, body, token) {
	var target = new URL(base);
	if (!/^https?:$/.test(target.protocol) || target.username || target.password || target.search || target.hash)
		throw new Error('请检查代理地址');
	if (!token)
		throw new Error('请先输入代理控制密钥');
	var response = await fetch(target.href.replace(/\/+$/, '') + path, {
		method: method || 'GET',
		headers: { 'Content-Type': 'application/json', 'X-Nypm4tidal-Token': token },
		redirect: 'error',
		credentials: 'omit',
		body: body ? JSON.stringify(body) : undefined
	});
	if (!response.ok)
		throw new Error(response.status === 401 ? '请检查代理控制密钥' : '代理请求失败');
	return response.json();
}

function row(label, input) {
	return E('div', { 'class': 'cbi-value' }, [
		E('label', { 'class': 'cbi-value-title' }, label),
		E('div', { 'class': 'cbi-value-field' }, input)
	]);
}

return view.extend({
	handleSaveApply: null,
	handleSave: null,
	handleReset: null,

	load: function () {
		return uci.load('nypm4tidal');
	},

	render: function () {
		var base = E('input', { 'class': 'cbi-input-text', 'id': 'nypm-proxy-url', 'value': endpoint() });
		var server = E('input', { 'class': 'cbi-input-text', 'id': 'nypm-server-url', 'type': 'url' });
		var token = E('input', { 'class': 'cbi-input-text', 'id': 'nypm-token', 'type': 'password', 'autocomplete': 'off' });
		var track = E('input', { 'class': 'cbi-input-text', 'id': 'nypm-track', 'type': 'number', 'min': '1' });
		var quality = E('select', { 'class': 'cbi-input-select', 'id': 'nypm-quality' }, [
			E('option', { 'value': 'low' }, '标准'), E('option', { 'value': 'high' }, '较高'),
			E('option', { 'value': 'lossless' }, '无损'), E('option', { 'value': 'hires' }, 'Hi-Res')
		]);
		var status = E('pre', { 'id': 'nypm-status', 'style': 'white-space: pre-wrap' }, '正在读取状态…');
		var message = E('div', { 'class': 'alert-message warning', 'id': 'nypm-message', 'style': 'display:none' });

		function show(text, error) {
			message.style.display = text ? '' : 'none';
			message.className = error ? 'alert-message danger' : 'alert-message success';
			message.textContent = text || '';
		}
		function refresh() {
			if (!token.value || !base.value) {
				status.textContent = '请先在路由器配置中启用代理并设置控制密钥，再在此输入。';
				return;
			}
			return request(base.value, '/api/status', 'GET', null, token.value).then(function (value) {
				var mpd = value.mpd || {};
				status.textContent = (value.configured ? '已配置服务器' : '未配置服务器') +
					' · ' + (mpd.reachable ? 'MPD ' + mpd.state : 'MPD 不可用');
				if (!server.value && value.serverUrl) server.value = value.serverUrl;
			}).catch(function () { status.textContent = '无法获取状态，请检查代理地址和控制密钥'; });
		}

		base.onchange = function () {
			token.value = '';
			server.value = '';
			refresh();
		};
		token.onchange = refresh;

		function control(action, value) {
			request(base.value, '/api/control', 'POST', { action: action, value: value }, token.value)
				.then(function () { show('控制命令已发送'); refresh(); })
				.catch(function (error) { show(error.message, true); });
		}
		var connect = E('button', { 'class': 'cbi-button cbi-button-positive' }, '连接服务器');
		connect.onclick = function () {
			request(base.value, '/api/connect', 'POST', { serverUrl: server.value }, token.value)
				.then(function () { show('服务器连接配置已保存'); refresh(); })
				.catch(function (error) { show(error.message, true); });
		};
		var disconnect = E('button', { 'class': 'cbi-button cbi-button-reset' }, '断开服务器');
		disconnect.onclick = function () { request(base.value, '/api/disconnect', 'POST', {}, token.value).then(function () { server.value = ''; show('已断开'); refresh(); }).catch(function (error) { show(error.message, true); }); };
		var play = E('button', { 'class': 'cbi-button cbi-button-positive' }, '播放歌曲 ID');
		play.onclick = function () { var id = Number(track.value); if (!Number.isSafeInteger(id) || id <= 0) { show('请填写有效歌曲 ID', true); return; } request(base.value, '/api/play', 'POST', { trackId: id, quality: quality.value }, token.value).then(function () { show('播放命令已发送'); refresh(); }).catch(function (error) { show(error.message, true); }); };
		var controls = ['play', 'pause', 'stop', 'previous', 'next'].map(function (name) { var button = E('button', { 'class': 'cbi-button' }, name); button.onclick = function () { control(name); }; return button; });
		var volume = E('input', { 'type': 'range', 'min': '0', 'max': '1', 'step': '0.01', 'value': '1' });
		volume.onchange = function () { control('volume', Number(volume.value)); };

		var map = E('div', { 'class': 'cbi-map' }, [
			E('h2', {}, 'nypm4tidal 蓝牙播放代理'),
			E('div', { 'class': 'cbi-map-descr' }, 'Rust 服务直连 nypm4tidal 服务器取音频，再交给本机 MPD / PulseAudio / BlueZ。网页只发送控制指令。'),
			message,
			E('div', { 'class': 'cbi-section' }, [
				E('h3', {}, '连接'), row('Rust 代理地址', base), row('nypm4tidal 服务器地址', server), row('控制密钥（可选）', token), E('div', { 'class': 'cbi-value-field' }, [connect, ' ', disconnect])
			]),
			E('div', { 'class': 'cbi-section' }, [
				E('h3', {}, '播放测试'), row('歌曲 ID', track), row('音质', quality), E('div', { 'class': 'cbi-value-field' }, [play, ' '].concat(controls)), row('音量', volume)
			]),
			E('div', { 'class': 'cbi-section' }, [E('h3', {}, '状态'), status])
		]);
		refresh();
		poll.add(refresh, 5);
		return map;
	}
});
