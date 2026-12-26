'use strict';
'require view';
'require dom';
'require form';
'require poll';
'require rpc';
'require ui';
'require tools.widgets as widgets';

var callStatus = rpc.declare({
	object: 'rustylab',
	method: 'status',
	expect: { '': {} }
});

var callSetPassword = rpc.declare({
	object: 'rustylab',
	method: 'set_password',
	params: [ 'password' ],
	expect: { ok: false }
});

function statusLine(st) {
	if (!st.password)
		return E('p', {}, _('Not running: there is no password yet. Set one below.'));
	if (!st.running)
		return E('p', {}, _('Not running. The system log says why.'));

	/* The console is a page of its own and asks for the password itself. */
	return E('p', {}, [
		_('Running.'), ' ',
		E('a', {
			'class': 'btn cbi-button cbi-button-action',
			'href': 'http://%s:%d/'.format(st.address, st.port),
			'target': '_blank',
			'rel': 'noopener noreferrer'
		}, _('Open the console'))
	]);
}

return view.extend({
	load: function() {
		return L.resolveDefault(callStatus(), {});
	},

	render: function(st) {
		var m, s, o;

		m = new form.Map('rustylab', _('RustyLab OS'),
			_('Web console of the RustyLab OS router agent. It uses plain HTTP: keep it inside the home network.'));

		s = m.section(form.NamedSection, 'agent', 'agent');
		s.render = L.bind(function(render) {
			return Promise.resolve(render.apply(s, [])).then(function(node) {
				return E('div', {}, [ E('div', { 'id': 'rustylab-status' }, statusLine(st)), node ]);
			});
		}, s, s.render);

		o = s.option(form.Flag, 'enabled', _('Enabled'));
		o.default = o.enabled;
		o.rmempty = false;

		o = s.option(widgets.NetworkSelect, 'interface', _('Network'),
			_('The console answers only on the address of this network.'));
		o.nocreate = true;
		o.default = 'lan';
		o.rmempty = false;

		o = s.option(form.Value, 'port', _('Port'));
		o.datatype = 'port';
		o.default = '4180';
		o.rmempty = false;

		o = s.option(form.Value, 'wan', _('Internet connection'),
			_('Whose traffic counts as internet traffic: "auto", a network or a device.'));
		o.value('auto', _('automatic'));
		o.validate = function(section_id, value) {
			return /^[A-Za-z0-9_.@-]{1,15}$/.test(value) || _('Enter "auto", a network or a device');
		};
		o.default = 'auto';
		o.rmempty = false;

		o = s.option(form.Value, '_password', _('New password'),
			_('Leave this empty to keep the present one. The console does not start without a password.'));
		o.password = true;
		o.rmempty = true;
		o.cfgvalue = function() { return ''; };
		o.validate = function(section_id, value) {
			return !value || value.trim().length >= 8 || _('Use at least 8 characters');
		};
		o.remove = function() {};
		o.write = function(section_id, value) {
			return callSetPassword(value).then(function(ok) {
				if (!ok)
					throw new Error(_('The password could not be saved'));
				ui.addNotification(null, E('p', {}, _('The new password is saved.')), 'info');
			});
		};

		/* Saving starts and stops the agent, so the line at the top is kept up to date. */
		poll.add(function() {
			return L.resolveDefault(callStatus(), null).then(function(now) {
				var line = document.getElementById('rustylab-status');
				if (now && line) {
					st = now;
					dom.content(line, statusLine(st));
				}
			});
		}, 5);

		return m.render();
	}
});
