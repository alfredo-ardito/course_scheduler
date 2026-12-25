pub mod backup;
pub mod classrooms;
pub mod course_students;
pub mod courses;
pub mod employees;
pub mod holidays;
pub mod matrix;
pub mod pages;
pub mod reports;
pub mod schedule;
pub mod school;
pub mod students;
pub mod subjects;

use axum::Router;

use crate::AppState;

pub fn api_router() -> Router<AppState> {
    Router::new()
        .merge(school::router())
        .merge(employees::router())
        .merge(subjects::router())
        .merge(classrooms::router())
        .merge(students::router())
        .merge(holidays::router())
        .merge(courses::router())
        .merge(schedule::router())
}
