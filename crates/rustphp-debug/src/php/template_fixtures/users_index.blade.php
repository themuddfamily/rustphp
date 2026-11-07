<!DOCTYPE html>
<html>
<head>
    @vite(['resources/css/app.css', 'resources/js/app.js'])
    <link rel="icon" href="{{ asset('images/logo.png') }}">
</head>
<body>
    <livewire:counter />
    @foreach ($users as $user)
        <a href="{{ route('users.show', $user) }}">{{ $user->name }}</a>
    @endforeach
</body>
</html>
