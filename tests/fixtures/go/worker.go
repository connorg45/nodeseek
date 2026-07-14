// Package worker is a fixture: a non-main package that logs with fmt.Println,
// which is exactly what the go-no-fmt-println rule flags.
package worker

import (
	"errors"
	"fmt"
)

type Job struct {
	ID   string
	Body []byte
}

func Process(job Job) error {
	if len(job.Body) == 0 {
		fmt.Println("empty job body", job.ID)
		return errors.New("empty body")
	}

	fmt.Println("processing", job.ID)
	if err := handle(job); err != nil {
		fmt.Println("failed", job.ID, err)
		return err
	}
	return nil
}

func handle(job Job) error {
	if job.ID == "" {
		return errors.New("missing id")
	}
	return nil
}

func Describe(job Job) string {
	return fmt.Sprintf("job %s (%d bytes)", job.ID, len(job.Body))
}
