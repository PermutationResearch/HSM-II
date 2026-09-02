        const API_BASE = window.location.origin;
        let jwtToken = localStorage.getItem('hsm_jwt');
        const THEME_KEY = 'hsm_theme';

        function resolveTheme() {
            const saved = localStorage.getItem(THEME_KEY);
            if (saved === 'dark' || saved === 'light') return saved;
            const systemPrefersLight = window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches;
            return systemPrefersLight ? 'light' : 'dark';
        }

        function applyTheme(theme) {
            document.documentElement.setAttribute('data-theme', theme);
            localStorage.setItem(THEME_KEY, theme);
            const btn = document.getElementById('theme-toggle');
            if (btn) btn.textContent = theme === 'light' ? '[ MODE: LIGHT ]' : '[ MODE: DARK ]';
        }

        applyTheme(resolveTheme());
        const themeBtn = document.getElementById('theme-toggle');
        if (themeBtn) {
            themeBtn.addEventListener('click', function() {
                const next = document.documentElement.getAttribute('data-theme') === 'light' ? 'dark' : 'light';
                applyTheme(next);
            });
        }
        
        if (jwtToken) {
            document.getElementById('api-key-modal').classList.add('hidden');
            document.getElementById('connection-status').textContent = 'Connected';
            document.getElementById('connection-status').className = 'status connected';
        }

        async function authenticate() {
            const key = document.getElementById('api-key-input').value.trim();
            if (!key) return;
            
            // In real implementation, this would call the auth endpoint
            localStorage.setItem('hsm_jwt', 'demo_token');
            location.reload();
        }

        async function sendMessage() {
            const input = document.getElementById('message-input');
            const text = input.value.trim();
            if (!text) return;
            
            input.value = '';
            addMessage('user', text);
            
            // Demo response - in real app, call API
            setTimeout(() => {
                addMessage('assistant', 'This is a demo response. Connect the backend to enable real AI responses.');
            }, 500);
        }

        function addMessage(role, content) {
            const messages = document.getElementById('messages');
            const div = document.createElement('div');
            div.className = `message ${role}`;
            const avatar = document.createElement('div');
            avatar.className = 'avatar';
            avatar.textContent = role === 'user' ? 'You' : 'AI';
            const bubble = document.createElement('div');
            bubble.className = 'bubble';
            bubble.textContent = content;
            div.append(avatar, bubble);
            messages.appendChild(div);
            messages.scrollTop = messages.scrollHeight;
        }

        function newConversation() {
            document.getElementById('messages').replaceChildren();
        }

        document.getElementById('authenticate-btn').addEventListener('click', authenticate);
        document.getElementById('new-chat-btn').addEventListener('click', newConversation);
        document.getElementById('send-btn').addEventListener('click', sendMessage);
