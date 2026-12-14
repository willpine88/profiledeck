const colors = ['#f5a764', '#72b3fa', '#6ed8b3', '#b99bfc', '#f188a5', '#e5cd76'];
const number = Number(new URLSearchParams(location.search).get('profile'));
const id = Number.isInteger(number) && number >= 1 && number <= colors.length ? number : 1;
document.documentElement.style.setProperty('--accent', colors[id - 1]);
document.getElementById('profile').textContent = id;
document.getElementById('number').textContent = '· ' + String(id).padStart(2, '0');
