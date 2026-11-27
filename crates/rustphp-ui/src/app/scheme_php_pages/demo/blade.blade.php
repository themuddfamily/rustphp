@extends('layouts.shed')
@section('rack')
    {{-- Each hook shows its tool --}}
    <ul>{{ $hooks }}</ul>
    @include('tools.list')
@endsection
